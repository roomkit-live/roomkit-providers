"""Single-speaker speech and full-duplex dialogues with Gradium."""

from collections.abc import AsyncGenerator, AsyncIterator, Mapping, Sequence
from contextlib import aclosing
from dataclasses import dataclass
from typing import Any, Literal

from pydantic import Field, SecretStr
from roomkit.voice import AudioChunk, DialogueTurn

from .. import _native, _process
from ._config import Config
from ._provider import Provider, drive, lines, script

__all__ = ["GradiumTTSConfig", "GradiumTTSProvider", "GradiumDialogueEvent"]


class GradiumTTSConfig(Config, vendor="gradium", extra="forbid"):
    """Named setup options. Explicit json_config fields take precedence."""

    api_key: SecretStr = Field(repr=False, exclude=True, min_length=1)
    voice_id: str = Field(default="default", pattern=r"\S")
    region: Literal["us", "eu"] = "us"
    model_name: str = "default"
    output_format: str = "pcm_16000"
    padding_bonus: float | None = Field(default=None, allow_inf_nan=False)
    temperature: float | None = Field(default=None, allow_inf_nan=False)
    cfg_coef: float | None = Field(default=None, allow_inf_nan=False)
    rewrite_rules: str | None = None
    json_config: dict[str, Any] | None = Field(default=None, repr=False)
    turn_gap: int | None = Field(default=None, ge=0, le=250, strict=True)


@dataclass(frozen=True, slots=True)
class GradiumDialogueEvent:
    """One spoken word or audio packet on the dialogue timeline."""

    speaker: str | None
    start_s: float | None
    stop_s: float | None
    audio: AudioChunk | None = None
    text: str | None = None


class GradiumTTSProvider(Provider[GradiumTTSConfig], config=GradiumTTSConfig):
    """Open a separate session per utterance or cast."""

    def __init__(self, config: GradiumTTSConfig) -> None:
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
    ) -> AsyncGenerator[GradiumDialogueEvent]:
        """Receive timestamps and words alongside a mix or per-speaker PCM."""
        _process.enter()
        stream = _native._Synthesizer.gradium_events(
            self._options.model_dump_json(),
            {"api_key": self._options.api_key},
            dict(voices),
            separate_output_streams,
        )
        async with aclosing(drive(stream, lines(turns))) as events:
            async for chunk, metadata in events:
                if metadata is not None:
                    speaker, start, stop, text = metadata
                    yield GradiumDialogueEvent(
                        speaker, start, stop, chunk if chunk.data else None, text
                    )
