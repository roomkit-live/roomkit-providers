"""Speaker-conditioned local recognition with the Rust Multitalker TDT provider."""

from __future__ import annotations

from pathlib import Path
from typing import TYPE_CHECKING

from roomkit.voice.audio_frame import AudioFrame
from roomkit.voice.base import AudioChunk, SpeakerSegment, TranscriptionResult
from roomkit.voice.stt.base import STTProvider

from roomkit_providers import _native, _process

if TYPE_CHECKING:
    from roomkit.models.event import AudioContent


class _PassageRecognizer:
    def __init__(self, native: _native.ParakeetRecognizer) -> None:
        self._native = native

    async def transcribe(
        self, audio: AudioContent | AudioChunk | AudioFrame, *, language: str | None = None
    ) -> TranscriptionResult:
        _process.enter()
        if isinstance(audio, AudioFrame) and audio.sample_width == 2:
            encoding = "pcm_s16le"
        elif isinstance(audio, AudioChunk):
            encoding = audio.format
        else:
            raise ValueError("Parakeet Multitalker TDT expects mono PCM16 at 16 kHz")
        text, segments = await self._native.transcribe(
            audio.data, audio.sample_rate, audio.channels, encoding
        )
        return TranscriptionResult(text=text, segments=[SpeakerSegment(*s) for s in segments])


class ParakeetMultitalkerSTTProvider(STTProvider):
    """Transcribe mixed mono speech locally, keeping speaker labels per binding."""

    def __init__(self, model_dir: str | Path, diarizer_path: str | Path) -> None:
        native_type = getattr(_native, "ParakeetRecognizer", None)
        if native_type is None:
            raise RuntimeError("build roomkit-providers with the parakeet feature to use local STT")
        _process.start()
        self._native: _native.ParakeetRecognizer | None = native_type(model_dir, diarizer_path)

    def _recognizer(self) -> _native.ParakeetRecognizer:
        if self._native is None:
            raise RuntimeError("the Parakeet recognizer is closed")
        return self._native

    async def close(self) -> None:
        self._native = None

    @property
    def supports_diarization(self) -> bool:
        return True

    @property
    def supports_segmented_diarization(self) -> bool:
        return True

    def open_diarization_session(self) -> _PassageRecognizer:
        _process.enter()
        return _PassageRecognizer(self._recognizer().open_session())

    async def transcribe(
        self, audio: AudioContent | AudioChunk | AudioFrame, *, language: str | None = None
    ) -> TranscriptionResult:
        return await _PassageRecognizer(self._recognizer()).transcribe(audio, language=language)
