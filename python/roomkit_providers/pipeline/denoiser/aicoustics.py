"""Speech enhancement provider using ai|coustics Quail models.

Uses the ``aic-sdk`` package 4.x (Rust + PyO3) for on-device neural noise
suppression, dereverberation, and speaker isolation (Voice Focus). The SDK
needs a license key::

    pip install roomkit-providers[aicoustics]

Usage::

    from roomkit_providers.pipeline.denoiser.aicoustics import (
        AICousticsDenoiserConfig, AICousticsDenoiserProvider,
    )

    denoiser = AICousticsDenoiserProvider(
        AICousticsDenoiserConfig(model="quail-vf-2.3-l-16khz")
    )
    config = AudioPipelineConfig(denoiser=denoiser)
"""

from __future__ import annotations

import logging
import os
import threading
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any

from roomkit.voice.pipeline.denoiser import DenoiserProvider

if TYPE_CHECKING:
    import numpy as np
    from roomkit.voice import AudioFrame

__all__ = ["AICousticsDenoiserConfig", "AICousticsDenoiserProvider"]

logger = logging.getLogger(__name__)


def _pcm_s16le_to_float32(data: bytes) -> np.ndarray[Any, Any]:
    """Convert PCM signed 16-bit little-endian bytes to float32 array in [-1, 1]."""
    import numpy as np

    return np.frombuffer(data, dtype=np.int16).astype(np.float32) / 32768.0


def _float32_to_pcm_s16le(samples: np.ndarray[Any, Any]) -> bytes:
    """Convert float32 array in [-1, 1] to PCM signed 16-bit little-endian bytes."""
    import numpy as np

    arr = np.asarray(samples, dtype=np.float32)
    return bytes(np.clip(arr * 32767, -32767, 32767).astype(np.int16).tobytes())


@dataclass
class AICousticsDenoiserConfig:
    """Configuration for the ai|coustics Quail denoiser.

    Attributes:
        model: Model identifier for download (e.g. ``"quail-vf-2.3-l-16khz"``).
            It must have a version for the installed SDK, see
            https://artifacts.ai-coustics.io.
        model_dir: Local cache directory for downloaded models.
        license_key: SDK license key.  Defaults to the ``AIC_SDK_LICENSE``
            environment variable if not provided.
        enhancement_level: Enhancement strength from 0.0 (off) to 1.0
            (maximum).
        num_channels: Number of audio channels (1 = mono, 2 = stereo).
            Each channel has its own enhancer.
        sample_rate: Rate of the PCM to process.
    """

    model: str = "quail-vf-2.3-l-16khz"
    model_dir: str = "./models"
    license_key: str = field(default="", repr=False)
    enhancement_level: float = 0.8
    num_channels: int = 1
    sample_rate: int = 16000
    _resolved_license_key: str = field(init=False, repr=False)

    def __post_init__(self) -> None:
        if not 0.0 <= self.enhancement_level <= 1.0:
            raise ValueError("enhancement_level must be between 0 and 1")
        if self.num_channels not in (1, 2):
            raise ValueError("num_channels must be 1 or 2")
        if self.sample_rate <= 0:
            raise ValueError("sample_rate must be positive")
        self._resolved_license_key = self.license_key or os.environ.get("AIC_SDK_LICENSE", "")


@dataclass
class _StreamState:
    """One stream's enhancers, one per channel, and its chunking buffer.

    An Enhancer carries the model's recurrent state, so two speakers
    through one enhancer would each be enhanced against the other's
    residue.  The buffer holds the sub-block remainder between calls.
    """

    enhancers: list[Any] = field(default_factory=list)
    failed: bool = False
    block_size: int = 0
    buffer: bytes = b""
    output_buffer: bytes = b""
    chunking: bool = False
    lock: threading.Lock = field(default_factory=threading.Lock)


class AICousticsDenoiserProvider(DenoiserProvider):
    """Denoiser provider using ai|coustics Quail speech enhancement.

    The model is downloaded and the enhancer created on the first call to
    :meth:`process`.  If that fails, the stream passes through unchanged
    until :meth:`reset`.
    ``aic-sdk`` must be installed (``pip install roomkit-providers[aicoustics]``).

    Parameters:
        config: Provider configuration.
    """

    def __init__(self, config: AICousticsDenoiserConfig | None = None) -> None:
        try:
            import aic_sdk  # noqa: F401
        except ImportError as exc:
            raise ImportError(
                "aic-sdk is required for AICousticsDenoiserProvider. "
                "Install it with: pip install roomkit-providers[aicoustics]"
            ) from exc

        self._config = config or AICousticsDenoiserConfig()
        self._aic: Any = __import__("aic_sdk")
        self._model: Any = None
        self._model_lock = threading.Lock()
        self._streams: dict[str, _StreamState] = {}
        # Guards _streams itself — the per-stream lock guards its contents.
        self._streams_lock = threading.Lock()
        self._warned_formats: set[tuple[int, int, int, int]] = set()
        self._closed = False

    @property
    def name(self) -> str:
        return "aicoustics"

    def _state_for(self, stream: str) -> _StreamState | None:
        """Get or create this stream's state (without its enhancers)."""
        with self._streams_lock:
            if self._closed:
                return None
            return self._streams.setdefault(stream, _StreamState())

    def _load_model(self) -> Any:
        """Download the model once. Every stream's enhancer shares it."""
        with self._model_lock:
            if self._model is None:
                cfg = self._config
                path = self._aic.Model.download(cfg.model, cfg.model_dir)
                self._model = self._aic.Model.from_file(path)
                logger.debug("AICoustics: loaded model=%s from %s", cfg.model, path)
            return self._model

    def _ensure_enhancers(self, st: _StreamState) -> None:
        """Create this stream's enhancers. Caller holds ``st.lock``."""
        if st.enhancers:
            return

        cfg = self._config
        aic = self._aic
        model = self._load_model()
        audio_config = aic.AudioConfig.optimal(model, sample_rate=cfg.sample_rate)
        enhancers = []
        for _ in range(cfg.num_channels):
            enhancer = aic.Enhancer(model, cfg._resolved_license_key, audio_config)
            enhancer.get_context().set_parameter(
                aic.EnhancerParameter.EnhancementLevel, cfg.enhancement_level
            )
            enhancers.append(enhancer)
        st.block_size = audio_config.block_size
        st.enhancers = enhancers

        logger.info(
            "AICoustics: created enhancer model=%s block_size=%d enhancement=%.2f",
            cfg.model,
            st.block_size,
            cfg.enhancement_level,
        )

    def process(self, frame: AudioFrame, stream: str) -> AudioFrame:
        """Denoise an audio frame using Quail speech enhancement.

        Buffers incoming PCM to match the SDK's expected block size,
        then processes complete chunks.  Any remainder is held for
        the next call.
        """
        if not self._matches_format(frame):
            return frame
        st = self._state_for(stream)
        if st is None:
            return frame
        with st.lock:
            return self._process_locked(frame, st)

    def _process_locked(self, frame: AudioFrame, st: _StreamState) -> AudioFrame:
        if st.failed:
            return frame
        try:
            self._ensure_enhancers(st)
        except Exception:
            # A retry on every frame would download again on the audio path.
            st.failed = True
            logger.warning(
                "AICoustics: failed to initialize, passing this stream through",
                exc_info=True,
            )
            return frame

        try:
            from roomkit.voice import AudioFrame

            # Each block is block_size samples × 2 bytes (int16) per channel.
            chunk_bytes = st.block_size * 2 * self._config.num_channels
            if chunk_bytes <= 0:
                return frame

            if not st.chunking and not st.buffer and len(frame.data) % chunk_bytes == 0:
                out_data = b"".join(
                    self._process_chunk(st, frame.data[offset : offset + chunk_bytes])
                    for offset in range(0, len(frame.data), chunk_bytes)
                )
            else:
                if not st.chunking:
                    st.chunking = True
                    st.output_buffer += b"\x00" * chunk_bytes
                st.buffer += frame.data
                while len(st.buffer) >= chunk_bytes:
                    chunk = st.buffer[:chunk_bytes]
                    st.buffer = st.buffer[chunk_bytes:]
                    st.output_buffer += self._process_chunk(st, chunk)
                out_data = st.output_buffer[: len(frame.data)]
                st.output_buffer = st.output_buffer[len(frame.data) :]

            metadata = dict(frame.metadata)
            metadata["noise_suppressed"] = True
            return AudioFrame(
                data=out_data,
                sample_rate=frame.sample_rate,
                channels=frame.channels,
                sample_width=frame.sample_width,
                timestamp_ms=frame.timestamp_ms,
                metadata=metadata,
            )
        except Exception:
            st.buffer = b""
            st.output_buffer = b""
            st.chunking = False
            logger.warning(
                "AICoustics: error during processing, passing through",
                exc_info=True,
            )
            return frame

    def _process_chunk(self, st: _StreamState, chunk: bytes) -> bytes:
        """Enhance one exact Quail block. Caller holds ``st.lock``."""
        import numpy as np

        float_samples = _pcm_s16le_to_float32(chunk)
        # Input PCM is interleaved. An enhancer takes the samples of one channel.
        channels = float_samples.reshape(st.block_size, self._config.num_channels).T
        enhanced = [
            enhancer.process(samples)
            for enhancer, samples in zip(st.enhancers, channels, strict=True)
        ]
        output = _float32_to_pcm_s16le(np.stack(enhanced, axis=1).reshape(-1))
        if len(output) != len(chunk):
            raise RuntimeError(
                f"AICoustics returned {len(output)} bytes for a {len(chunk)}-byte block"
            )
        return output

    def reset(self, stream: str) -> None:
        """Drop this stream's enhancers and its buffer.

        The next frame for this stream builds fresh enhancers, which is
        what clears the model's recurrent state.
        """
        with self._streams_lock:
            self._streams.pop(stream, None)

    def close(self) -> None:
        """Release every stream's enhancers and the model."""
        with self._streams_lock:
            self._closed = True
            self._streams.clear()
        with self._model_lock:
            self._model = None

    def _matches_format(self, frame: AudioFrame) -> bool:
        actual = (frame.sample_rate, frame.channels, frame.sample_width)
        valid = (
            actual == (self._config.sample_rate, self._config.num_channels, 2)
            and len(frame.data) % (2 * self._config.num_channels) == 0
        )
        if valid:
            return True
        key = (*actual, len(frame.data))
        if key not in self._warned_formats:
            self._warned_formats.add(key)
            logger.warning(
                "AICoustics requires %dHz/%dch/2-byte aligned PCM; got "
                "%dHz/%dch/%d-byte with %d bytes; frame ignored",
                self._config.sample_rate,
                self._config.num_channels,
                *actual,
                len(frame.data),
            )
        return False
