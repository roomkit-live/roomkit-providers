"""Pass complete text and incremental text to the same native speech provider."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncIterator
from contextlib import aclosing
from typing import ClassVar

import roomkit.voice.tts as tts
from pydantic import TypeAdapter
from roomkit.models import AudioContent
from roomkit.voice import AudioChunk, TTSContext, TTSProvider, VoiceInfo

from .. import _native, _process
from ..llm._config import secret_members
from ..llm._failure import failing_as_roomkit
from ._config import Config

_VOICES = TypeAdapter(list[VoiceInfo])


class Provider[C](TTSProvider):
    """A RoomKit synthesizer backed by the shared native extension."""

    _configured_by: ClassVar[type[Config]]

    def __init_subclass__(cls, *, config: type[Config] | None = None) -> None:
        super().__init_subclass__()
        if config is not None:
            cls._configured_by = config

    def __init__(self, config: C | None = None) -> None:
        _process.enter()
        own = self._configured_by
        if config is None:
            options = own()
        elif type(config) is own or own._accepts_sdk(config):
            options = own.model_validate(config, from_attributes=True)
        else:
            raise TypeError("expected a configuration for this speech provider")
        _process.start()
        secrets = {name: getattr(options, name) for name in secret_members(own)}
        self._native = _native._Synthesizer(
            own._vendor, options.model_dump_json(), secrets, self._runtime(options)
        )
        self._name, self._voice, self._streaming, self._sentences = self._native.info()

    @staticmethod
    def _runtime(options: Config) -> str | None:
        return None

    @property
    def name(self) -> str:
        return self._name

    @property
    def default_voice(self) -> str | None:
        return self._voice

    @property
    def supports_streaming_input(self) -> bool:
        # RoomKit 0.123 only knows the original token stream. Keep the
        # direct implementation available to channels on that release.
        return self._streaming or (self._sentences and not hasattr(tts, "TTSMode"))

    @property
    def supports_sentence_synthesis(self) -> bool:
        return self._sentences

    async def warmup(self) -> None:
        _process.enter()
        with failing_as_roomkit():
            await self._native.warmup()

    async def close(self) -> None:
        _process.enter()
        with failing_as_roomkit():
            await self._native.close()

    @classmethod
    def available_voices(cls) -> list[VoiceInfo]:
        """Return the offline voice catalogue without credentials or a connection."""
        return _VOICES.validate_json(_native._Synthesizer.presets(cls._configured_by._vendor))

    async def list_voices(
        self, *, language: str | None = None, gender: str | None = None, query: str | None = None
    ) -> list[VoiceInfo]:
        _process.enter()
        with failing_as_roomkit():
            return _VOICES.validate_json(await self._native.voices(language, gender, query))

    async def synthesize(self, text: str, *, voice: str | None = None) -> AudioContent:
        _process.enter()
        with failing_as_roomkit():
            url, mime, duration, transcript = await self._native.synthesize(text, voice)
        return AudioContent(
            url=url, mime_type=mime, duration_seconds=duration, transcript=transcript
        )

    async def synthesize_stream(
        self, text: str, *, voice: str | None = None, context: TTSContext | None = None
    ) -> AsyncIterator[AudioChunk]:
        async with aclosing(self._frames(text, voice, None)) as frames:
            async for frame in frames:
                yield frame

    async def synthesize_stream_input(
        self,
        text_stream: AsyncIterator[str],
        *,
        voice: str | None = None,
        context: TTSContext | None = None,
    ) -> AsyncIterator[AudioChunk]:
        async with aclosing(self._frames(None, voice, text_stream)) as frames:
            async for frame in frames:
                yield frame

    async def _frames(
        self, text: str | None, voice: str | None, source: AsyncIterator[str] | None
    ) -> AsyncIterator[AudioChunk]:
        _process.enter()
        stream = self._native.stream(text, voice)
        pending = None
        read = None
        try:
            while True:
                _process.enter()
                with failing_as_roomkit():
                    if pending is None:
                        frame = await stream.next()
                    else:
                        # A slow next token must not delay incoming audio. Only
                        # pull the source when the native provider asks for it.
                        read = asyncio.ensure_future(stream.next())
                        await asyncio.wait((read, pending), return_when=asyncio.FIRST_COMPLETED)
                        if pending.done():
                            stream.supply(pending.result())
                            pending = None
                        frame = await read
                        read = None
                if frame is None:
                    if source is None or pending is not None:
                        raise RuntimeError("unexpected speech input request")
                    pending = asyncio.ensure_future(anext(source, None))
                    continue
                chunk = AudioChunk(*frame)
                yield chunk
                if chunk.is_final:
                    return
        finally:
            tasks = [task for task in (read, pending) if task is not None]
            for task in tasks:
                task.cancel()
            if tasks:
                await asyncio.gather(*tasks, return_exceptions=True)
            del stream
