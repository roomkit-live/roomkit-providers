"""Bridge a native speech recognizer into the RoomKit voice contract."""

from __future__ import annotations

import asyncio
import json
import sys
from collections.abc import AsyncIterator, Awaitable
from contextlib import suppress
from importlib.metadata import PackageNotFoundError, distribution
from pathlib import Path
from time import perf_counter
from typing import Any, ClassVar, Literal
from urllib.parse import unquote, urlsplit

from roomkit.models import AudioContent
from roomkit.voice import AudioChunk, AudioFrame, SpeakerSegment, STTProvider, TranscriptionResult

from .. import _native, _process
from ..llm._failure import failing_as_roomkit
from ._config import Config, LocalConfig
from ._transcript import Transcript, TranscriptSegment, TranscriptWord


def _result(event: dict[str, Any]) -> TranscriptionResult:
    segments = [SpeakerSegment(*segment) for segment in event.pop("segments")]
    return TranscriptionResult(**event, segments=segments)


class _PassageRecognizer:
    def __init__(self, native: _native.SttRecognizer) -> None:
        self._native = native

    async def transcribe(
        self, audio: AudioContent | AudioChunk | AudioFrame, *, language: str | None = None
    ) -> TranscriptionResult:
        _process.enter()
        with failing_as_roomkit():
            if isinstance(audio, AudioFrame):
                result = await self._native.transcribe_frame(
                    audio.data, audio.sample_rate, audio.channels, audio.sample_width, language
                )
            elif isinstance(audio, AudioChunk):
                result = await self._native.transcribe(
                    audio.data, audio.sample_rate, audio.channels, audio.format, language
                )
            elif isinstance(audio, AudioContent):
                result = await self._native.transcribe_content(audio.url, audio.mime_type, language)
            else:
                raise ValueError("expected an audio frame, a PCM chunk or an inline audio data URI")
        return _result(json.loads(result))


class Provider[C: Config](STTProvider):
    """A local recognizer backed by the shared Rust STT bridge."""

    _config: ClassVar[type[Config]]

    def __init_subclass__(cls, *, config: type[Config] | None = None) -> None:
        super().__init_subclass__()
        if config is not None:
            cls._config = config

    def __init__(self, model_dir: str | Path, diarizer_path: str | Path) -> None:
        self._configure(self._config(model_dir=str(model_dir), diarizer_path=str(diarizer_path)))

    def _configure(self, config: Config, key: str | None = None) -> None:
        _process.enter()
        _native.SttRecognizer.require(config._vendor)
        _process.start()
        settings = config.model_dump_json()
        native = (
            _native.SttRecognizer(config._vendor, settings)
            if key is None
            else _native.SttRecognizer(config._vendor, settings, key)
        )
        self._native: _native.SttRecognizer | None = native
        self._diarization, self._segmented, self._language, self._previews = native.capabilities()

    def _recognizer(self) -> _native.SttRecognizer:
        if self._native is None:
            raise RuntimeError("the recognizer is closed")
        return self._native

    async def warmup(self) -> None:
        _process.enter()
        with failing_as_roomkit():
            await self._recognizer().warmup()

    async def close(self) -> None:
        if self._native is not None:
            _process.enter()
            native, self._native = self._native, None
            with failing_as_roomkit():
                await native.close()

    @property
    def supports_language_override(self) -> bool:
        return self._language

    @property
    def supports_batch_previews(self) -> bool:
        """Whether the native recognizer permits repeated passes on growing audio."""
        return self._previews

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


class WorkerProvider[C: Config](Provider[C]):
    """A local recognizer running in an isolated interpreter."""

    def __init__(
        self,
        model_dir: str | Path,
        python_executable: str | Path,
        *,
        language: str = "auto",
        transcript_mode: Literal["clean", "verbatim"] = "clean",
        word_timestamps: bool = False,
        max_tokens: int = 256,
        timeout_seconds: int = 60,
    ) -> None:
        self._configure(
            self._config(
                model_dir=str(model_dir),
                python_executable=str(python_executable),
                language=language,
                transcript_mode=transcript_mode,
                word_timestamps=word_timestamps,
                max_tokens=max_tokens,
                timeout_seconds=timeout_seconds,
            )
        )


class EmbeddedProvider[C: Config](Provider[C]):
    """A native recognizer loading a single local model file."""

    def __init__(
        self,
        model_path: str | Path,
        *,
        backend: str = "auto",
        language: str = "auto",
        transcript_mode: Literal["clean", "verbatim"] = "clean",
    ) -> None:
        self._configure(
            self._config(
                model_path=str(model_path),
                backend=backend,
                language=language,
                transcript_mode=transcript_mode,
            )
        )


def _request(
    client: _native.RecordingRecognizer, source: str | Path | AudioContent | AudioChunk | AudioFrame
) -> Awaitable[str]:
    if isinstance(source, (AudioChunk, AudioFrame)):
        if getattr(source, "sample_width", 2) != 2 or getattr(source, "format", "pcm") not in (
            "pcm",
            "pcm_s16le",
        ):
            raise ValueError("expected decoded PCM16")
        return client.pcm(source.data, source.sample_rate, source.channels)
    elif isinstance(source, AudioContent):
        return client.uri(source.url, source.mime_type)
    elif isinstance(source, str) and source.startswith(("data:", "http:", "https:")):
        return client.uri(source, "audio/wav")
    elif isinstance(source, (str, Path)):
        if isinstance(source, str) and source.startswith("file:"):
            if urlsplit(source).netloc not in ("", "localhost"):
                raise ValueError("expected a local recording path")
            source = Path(unquote(urlsplit(source).path))
        return client.path(Path(source))
    else:
        raise TypeError("expected audio or a recording path")


class RecordingProvider[C: Config](STTProvider):
    """A recognizer with a complete recording and timed transcript interface."""

    _config: ClassVar[type[Config]]

    def __init_subclass__(cls, *, config: type[Config]) -> None:
        super().__init_subclass__()
        cls._config = config

    def __init__(self, config: C) -> None:
        if not isinstance(config, self._config):
            raise TypeError("expected this recognizer's configuration")
        _process.enter()
        _native.SttRecognizer.require(config._vendor)
        _process.start()
        self._native: _native.RecordingRecognizer | None = _native.RecordingRecognizer(
            config._vendor,
            config.model_dump_json(),
            getattr(config, config._key).get_secret_value(),
        )
        self._segments = getattr(config, "speaker_segments", False)

    @property
    def name(self) -> str:
        return self._config._service_name

    @property
    def supports_streaming(self) -> bool:
        return False

    @property
    def supports_diarization(self) -> bool:
        return self._segments

    async def transcribe(
        self, audio: AudioContent | AudioChunk | AudioFrame, *, language: str | None = None
    ) -> TranscriptionResult:
        """Return the spoken text and optionally the speaker turns."""
        transcript = await self.transcribe_recording(audio)
        return TranscriptionResult(
            text=transcript.plain_text,
            language=transcript.language or None,
            segments=transcript.speaker_segments() if self._segments else [],
        )

    async def transcribe_recording(
        self, source: str | Path | AudioContent | AudioChunk | AudioFrame
    ) -> Transcript:
        """Use a trusted local path, a Files URI, inline audio or decoded PCM16."""
        _process.enter()
        client = self._native
        if client is None:
            raise RuntimeError("the recognizer is closed")
        with failing_as_roomkit():
            value = await _request(client, source)
        result = json.loads(value)
        return Transcript(
            language=result["language"],
            segments=[TranscriptSegment(**turn) for turn in result["segments"]],
            words=[TranscriptWord(**word) for word in result["words"]],
        )

    async def close(self) -> None:
        _process.enter()
        self._native = None


class StreamingProvider[C: Config](Provider[C]):
    """A recognizer with a duplex audio stream."""

    def __init__(self, config: C) -> None:
        if not isinstance(config, self._config):
            raise TypeError("expected this recognizer's configuration")
        self._configure_stream(config, getattr(config, config._key).get_secret_value())

    def _configure_stream(self, config: C, installation_or_key: str) -> None:
        self._configure(config, installation_or_key)
        self._streaming, self._speech_end, self._continuous, self._flush_on_input_error = (
            self._recognizer().streaming_capabilities()
        )

    @property
    def name(self) -> str:
        return getattr(self._config, "_service_name", None) or super().name

    @property
    def supports_streaming(self) -> bool:
        return self._streaming

    @property
    def supports_speech_end(self) -> bool:
        return self._speech_end

    @property
    def keeps_stream_across_turns(self) -> bool:
        return self._continuous

    async def transcribe_stream(
        self, audio_stream: AsyncIterator[AudioChunk], *, language: str | None = None
    ) -> AsyncIterator[TranscriptionResult]:
        _process.enter()
        source, output = self._recognizer().stream(language)

        async def upload() -> None:
            try:
                async for chunk in audio_stream:
                    sent = await source.send(
                        chunk.data, chunk.sample_rate, chunk.channels, chunk.format, chunk.is_final
                    )
                    if not sent or chunk.is_final:
                        return
            except asyncio.CancelledError:
                output.close()
                raise
            except Exception:
                if not self._flush_on_input_error:
                    output.close()
                    raise
                # Flush audio already accepted by the recognizer. The iterator
                # delivers its last final before re-raising the microphone error.
                await source.send(b"", 16000, 1, "pcm_s16le", True)
                raise
            await source.send(b"", 16000, 1, "pcm_s16le", True)

        task = asyncio.create_task(upload())
        try:
            while True:
                with failing_as_roomkit():
                    batch = await output.next()
                if batch is None:
                    break
                for event in json.loads(batch):
                    yield _result(event)
        finally:
            output.close()
            task.cancel()
            with suppress(asyncio.CancelledError):
                await task


def _library(vendor: str, version: str, provider: str) -> str:
    # Discover only the pinned C API from its installed distribution. Model
    # settings cannot supply an arbitrary shared library path.
    name = vendor.replace("_", "-")
    filename = {
        "win32": f"{name}-c-api.dll",
        "darwin": f"lib{name}-c-api.dylib",
    }.get(sys.platform, f"lib{name}-c-api.so")
    # CUDA wheels include their runtime. CPU wheels use the core distribution.
    try:
        package = distribution(name)
    except PackageNotFoundError:
        package = None
    if package is None or "+cuda" not in package.version:
        if provider == "cuda":
            raise ImportError(f"Install a {name} {version} CUDA wheel for provider='cuda'")
        try:
            package = distribution(f"{name}-core")
        except PackageNotFoundError:
            raise ImportError(f"Install roomkit-providers[{name}] to use {name} STT") from None
    if package.version.partition("+")[0] != version:
        raise ImportError(f"{name} STT requires the {version} runtime")
    path = Path(package.locate_file(f"{vendor}/lib/{filename}"))
    if not path.is_file():
        raise ImportError(f"The installed {name} runtime is missing {filename}")
    return str(path.resolve())


class LocalStreamingProvider[C: LocalConfig](StreamingProvider[C]):
    """An in-process recognizer with an optional installed C runtime."""

    def __init__(self, config: C) -> None:
        if not isinstance(config, self._config):
            raise TypeError("expected this recognizer's configuration")
        self._mode = config.mode
        self._configure_stream(
            config, _library(config._vendor, config._runtime_version, config.provider)
        )

    async def transcribe(
        self, audio: AudioContent | AudioChunk | AudioFrame, *, language: str | None = None
    ) -> TranscriptionResult:
        """Record inference time separately from the initial model load."""
        if isinstance(audio, AudioContent):
            raise ValueError("local recognition expects decoded PCM16 audio")
        telemetry = getattr(self, "_telemetry", None)
        if telemetry is None:
            return await super().transcribe(audio, language=language)
        await self.warmup()
        start = perf_counter()
        result = await super().transcribe(audio, language=language)
        telemetry.record_metric(
            "roomkit.stt.inference_ms",
            (perf_counter() - start) * 1000,
            unit="ms",
            attributes={"provider": self._config._vendor, "mode": self._mode},
        )
        return result
