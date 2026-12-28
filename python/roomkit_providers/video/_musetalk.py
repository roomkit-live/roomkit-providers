"""MuseTalk avatar provider — real-time lip-synced talking head.

Wraps the MuseTalk v1.5 model for audio-driven lip synchronization.
Requires a local MuseTalk installation (git clone) and GPU.

Usage::

    from roomkit_providers.video import MuseTalkAvatarProvider

    avatar = MuseTalkAvatarProvider(musetalk_dir="/path/to/MuseTalk")
    await avatar.start(image_bytes)
    frames = avatar.feed_audio(pcm_chunk, sample_rate=16000)

Install the musetalk extra and a local MuseTalk checkout with its models.
"""

from __future__ import annotations

import asyncio
import logging
import math
from pathlib import Path

import numpy as np
from roomkit.video import AvatarProvider, VideoFrame

from ._musetalk_model import Model

logger = logging.getLogger(__name__)
_RATE = 16000


class MuseTalkAvatarProvider(AvatarProvider):
    """Real-time lip-sync avatar using MuseTalk v1.5.

    Args:
        musetalk_dir: Path to the MuseTalk git clone directory.
        fps: Output video frame rate.
        batch_size: Inference batch size (higher = better GPU util,
            more VRAM). Default 8.
        device: PyTorch device (default ``"cuda"``).
        bbox_shift: Face bounding box shift for lip capture (default 0).
        whisper_dir: Whisper model dir inside MuseTalk.
    """

    def __init__(
        self,
        musetalk_dir: str,
        *,
        fps: int = 30,
        batch_size: int = 8,
        device: str = "cuda",
        bbox_shift: int = 0,
        whisper_dir: str = "models/whisper",
    ) -> None:
        self._musetalk_dir = Path(musetalk_dir).resolve()
        self._fps = fps
        self._batch_size = batch_size
        self._device = device
        self._bbox_shift = bbox_shift
        self._whisper_dir = whisper_dir

        if fps <= 0 or batch_size <= 0:
            raise ValueError("fps and batch_size must be positive")
        self._model: Model | None = None
        self._lifecycle = asyncio.Lock()
        self._buffer = bytearray()
        self._sample_rate = _RATE
        self._frames_sent = 0

    @property
    def name(self) -> str:
        return "musetalk"

    @property
    def fps(self) -> int:
        return self._fps

    @property
    def is_started(self) -> bool:
        return self._model is not None

    async def start(self, reference_image: bytes, *, width: int = 512, height: int = 512) -> None:
        """Prepare the portrait and load the networks off the event loop."""
        async with self._lifecycle:
            model = await asyncio.to_thread(Model, self, reference_image, width, height)
            self._reset_buffer()
            self._model = model

    def get_idle_frame(self) -> VideoFrame | None:
        """Return the reference portrait while the avatar is silent."""
        model = self._model
        return _frame(model._ref_image) if model is not None else None

    def _reset_buffer(self) -> None:
        self._buffer.clear()
        self._frames_sent = 0

    def feed_audio(self, pcm_data: bytes, sample_rate: int = _RATE) -> list[VideoFrame]:
        """Accept mono PCM16 and emit the frames covered by this audio."""
        if self._model is None:
            return []
        if sample_rate <= 0 or len(pcm_data) % 2:
            raise ValueError("expected whole PCM16 samples at a positive sample rate")
        if sample_rate != self._sample_rate:
            previous = self.flush()
            self._sample_rate = sample_rate
        else:
            previous = []
        self._buffer.extend(pcm_data)
        return previous + self._drain(final=False)

    def _drain(self, *, final: bool) -> list[VideoFrame]:
        model = self._model
        if model is None or not self._buffer:
            return []
        # Derive each boundary from the start of the turn. At 30 fps a
        # constant 533 samples per frame would lose 10 samples per second.
        rate = self._sample_rate
        start = math.ceil(self._frames_sent * rate / self._fps)
        end = start + len(self._buffer) // 2
        count = (end * self._fps // rate) - self._frames_sent
        if final:
            count = max(count, 1)
        if not count:
            return []
        self._frames_sent += count
        size = 2 * (math.ceil(self._frames_sent * rate / self._fps) - start)
        pcm = self._buffer[:size]
        del self._buffer[:size]
        audio = np.frombuffer(pcm, dtype="<i2").astype(np.float32) / 32768.0
        if rate != _RATE:
            import librosa

            audio = librosa.resample(audio, orig_sr=rate, target_sr=_RATE)
        # Whisper needs enough feature ticks for its ten-step context
        # window even when the caller supplied just one video frame.
        required = max(_RATE // 5, math.ceil(count * _RATE / self._fps))
        if len(audio) < required:
            audio = np.pad(audio, (0, required - len(audio)))
        return [_frame(image) for image in model.infer(audio, count, _RATE)]

    def flush(self) -> list[VideoFrame]:
        """Complete a partial frame with silence and reset the turn clock."""
        try:
            return self._drain(final=True)
        finally:
            self._reset_buffer()

    async def stop(self) -> None:
        async with self._lifecycle:
            self._model = None
            self._reset_buffer()


def _frame(image: np.ndarray) -> VideoFrame:
    height, width = image.shape[:2]
    return VideoFrame(
        data=image.tobytes(), codec="raw_rgb24", width=width, height=height, keyframe=True
    )
