"""Pass complete text and incremental text to the same native speech provider."""

from __future__ import annotations

import asyncio
import json
from collections.abc import AsyncGenerator, AsyncIterator, Mapping, Sequence
from contextlib import aclosing
from typing import ClassVar

import roomkit.voice.tts as tts
from pydantic import TypeAdapter
from roomkit.models import AudioContent
from roomkit.voice import AudioChunk, DialogueTurn, TTSContext, TTSProvider, VoiceInfo

from .. import _native, _process
from .._speech_runtime import library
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
        runtime = getattr(type(options), "_runtime", None)
        if runtime is None:
            return None
        return library(*runtime, getattr(options, "provider", "cpu"))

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

    @property
    def context_level(self) -> tts.TTSContextLevel:
        return tts.TTSContextLevel(self._native.context_level())

    def release_context(self, context_id: str) -> None:
        self._native.release_context(context_id)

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

    @property
    def max_dialogue_speakers(self) -> int:
        return self._native.dialogue_info()[0]

    @property
    def supports_dialogue_streaming(self) -> bool:
        return self._native.dialogue_info()[1]

    async def synthesize_dialogue(
        self, turns: Sequence[DialogueTurn], voices: Mapping[str, str]
    ) -> AudioContent:
        if not self.max_dialogue_speakers:
            return await super().synthesize_dialogue(turns, voices)
        _process.enter()
        with failing_as_roomkit():
            url, mime, duration, transcript = await self._native.dialogue(
                script(turns), dict(voices)
            )
        return AudioContent(
            url=url, mime_type=mime, duration_seconds=duration, transcript=transcript
        )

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
        async with aclosing(self._frames(text, voice, None, context)) as frames:
            async for frame in frames:
                yield frame

    async def synthesize_stream_input(
        self,
        text_stream: AsyncIterator[str],
        *,
        voice: str | None = None,
        context: TTSContext | None = None,
    ) -> AsyncIterator[AudioChunk]:
        async with aclosing(self._frames(None, voice, text_stream, context)) as frames:
            async for frame in frames:
                yield frame

    async def _frames(
        self,
        text: str | None,
        voice: str | None,
        source: AsyncIterator[str] | None,
        context: TTSContext | None,
    ) -> AsyncIterator[AudioChunk]:
        _process.enter()
        history = None
        if context is not None and self.context_level != tts.TTSContextLevel.NONE:
            history = json.dumps(
                {
                    "context_id": context.context_id,
                    "next_turn_id": context.next_turn_id,
                    "turns": [
                        {
                            "turn_id": t.turn_id,
                            "role": t.role,
                            "participant_id": t.participant_id,
                            "text": t.text,
                            "played_ms": t.played_ms,
                            "interrupted": t.interrupted,
                        }
                        for t in context.turns
                    ],
                }
            )
        stream = self._native.stream(text, voice, history, None)
        async with aclosing(drive(stream, source)) as frames:
            async for chunk, _ in frames:
                yield chunk


def script(turns: Sequence[DialogueTurn]) -> str:
    return json.dumps([turn.model_dump() for turn in turns])


async def lines(turns: AsyncIterator[DialogueTurn]) -> AsyncIterator[str]:
    async for turn in turns:
        yield turn.model_dump_json()


type Metadata = tuple[str | None, float | None, float | None, str | None]


async def drive(
    stream: _native._TtsStream, source: AsyncIterator[str] | None
) -> AsyncIterator[tuple[AudioChunk, Metadata | None]]:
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
            chunk = AudioChunk(*frame[:6])
            yield chunk, frame[6]
            if chunk.is_final:
                return
    finally:
        tasks = [task for task in (read, pending) if task is not None]
        for task in tasks:
            task.cancel()
        if tasks:
            await asyncio.gather(*tasks, return_exceptions=True)
        del stream


class TimelineProvider[C: Config, E](Provider[C]):
    """Stream dialogue audio and typed timing events from a native synthesizer."""

    _event: type[E]

    def __init_subclass__(cls, *, config: type[Config], event: type[E]) -> None:
        super().__init_subclass__(config=config)
        cls._event = event

    def __init__(self, config: C) -> None:
        super().__init__(config)
        self._options = config.model_copy(deep=True)

    async def synthesize_dialogue_stream(
        self, turns: Sequence[DialogueTurn], voices: Mapping[str, str]
    ) -> AsyncGenerator[AudioChunk]:
        _process.enter()
        stream = self._native.stream(script(turns), None, None, dict(voices))
        async with aclosing(drive(stream, None)) as frames:
            async for chunk, _ in frames:
                yield chunk

    async def synthesize_dialogue_stream_input(
        self, turns: AsyncIterator[DialogueTurn], voices: Mapping[str, str]
    ) -> AsyncGenerator[AudioChunk]:
        _process.enter()
        stream = self._native.stream(None, None, None, dict(voices))
        async with aclosing(drive(stream, lines(turns))) as frames:
            async for chunk, _ in frames:
                yield chunk

    async def dialogue_events(
        self,
        turns: AsyncIterator[DialogueTurn],
        voices: Mapping[str, str],
        *,
        separate_output_streams: bool = False,
    ) -> AsyncGenerator[E]:
        """Receive timestamps and words alongside a mix or per-speaker PCM."""
        _process.enter()
        stream = _native._Synthesizer.dialogue_events(
            self._configured_by._vendor,
            self._options.model_dump_json(),
            {name: getattr(self._options, name) for name in secret_members(self._configured_by)},
            dict(voices),
            separate_output_streams,
        )
        async with aclosing(drive(stream, lines(turns))) as events:
            async for chunk, metadata in events:
                if metadata is not None:
                    speaker, start, stop, text = metadata
                    yield self._event(speaker, start, stop, chunk if chunk.data else None, text)
