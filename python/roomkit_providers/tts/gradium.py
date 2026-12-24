"""Single-speaker speech and full-duplex dialogues with Gradium."""

from dataclasses import dataclass
from typing import Any, Literal

from pydantic import Field, SecretStr
from roomkit.voice import AudioChunk

from ._config import Config
from ._provider import TimelineProvider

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


class GradiumTTSProvider(
    TimelineProvider[GradiumTTSConfig, GradiumDialogueEvent],
    config=GradiumTTSConfig,
    event=GradiumDialogueEvent,
):
    """Open a separate session per utterance or cast."""
