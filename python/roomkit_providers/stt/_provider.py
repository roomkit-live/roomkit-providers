"""Bridge a native speech recognizer into the RoomKit voice contract."""

from __future__ import annotations

from pathlib import Path
from typing import TYPE_CHECKING, ClassVar

from roomkit.voice import AudioChunk, AudioFrame, SpeakerSegment, STTProvider, TranscriptionResult

from .. import _native, _process
from ._config import Config

if TYPE_CHECKING:
    from roomkit.models import AudioContent


class _PassageRecognizer:
    def __init__(self, native: _native.SttRecognizer) -> None:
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
            raise ValueError("the recognizer expects a PCM audio chunk or a 16-bit audio frame")
        text, segments = await self._native.transcribe(
            audio.data, audio.sample_rate, audio.channels, encoding, language
        )
        return TranscriptionResult(text=text, segments=[SpeakerSegment(*s) for s in segments])


class Provider[C: Config](STTProvider):
    """A local recognizer configured by its model directory and diarizer path."""

    _config: ClassVar[type[Config]]

    def __init_subclass__(cls, *, config: type[Config] | None = None) -> None:
        super().__init_subclass__()
        if config is not None:
            cls._config = config

    def __init__(self, model_dir: str | Path, diarizer_path: str | Path) -> None:
        config = self._config(model_dir=str(model_dir), diarizer_path=str(diarizer_path))
        _process.enter()
        _native.SttRecognizer.require(config._vendor)
        _process.start()
        native = _native.SttRecognizer(config._vendor, config.model_dump_json())
        self._native: _native.SttRecognizer | None = native
        self._diarization, self._segmented = native.capabilities()

    def _recognizer(self) -> _native.SttRecognizer:
        if self._native is None:
            raise RuntimeError("the recognizer is closed")
        return self._native

    async def close(self) -> None:
        self._native = None

    @property
    def supports_diarization(self) -> bool:
        return self._diarization

    @property
    def supports_segmented_diarization(self) -> bool:
        return self._segmented

    def open_diarization_session(self) -> _PassageRecognizer:
        _process.enter()
        return _PassageRecognizer(self._recognizer().open_session())

    async def transcribe(
        self, audio: AudioContent | AudioChunk | AudioFrame, *, language: str | None = None
    ) -> TranscriptionResult:
        return await _PassageRecognizer(self._recognizer()).transcribe(audio, language=language)
