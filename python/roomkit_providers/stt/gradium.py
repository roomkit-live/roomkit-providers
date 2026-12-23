"""Gradium recognition on the native streaming bridge."""

from typing import ClassVar, Literal

from pydantic import Field, JsonValue, SecretStr, field_validator

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["GradiumSTTConfig", "GradiumSTTProvider"]


class GradiumSTTConfig(Config, vendor="gradium", extra="forbid"):
    """Settings shared by recorded mono PCM and live microphone streams."""

    _service_name: ClassVar[str] = "GradiumSTT"
    api_key: SecretStr = Field(repr=False, exclude=True)
    region: Literal["us", "eu"] = "us"
    model_name: str = Field(default="default", min_length=1)
    input_format: Literal["pcm"] = "pcm"
    language: str | None = None
    json_config: dict[str, JsonValue] | None = Field(default=None, repr=False)
    connect_buffer_ms: int = Field(default=0, ge=0, le=2**32 - 1)
    delay_in_frames: int = Field(default=7, ge=7, le=2**32 - 1)
    vad_threshold: float = Field(default=0.5, ge=0.0, le=1.0)
    vad_steps: int = Field(default=3, ge=1, le=2**32 - 1)
    timeout_s: float = Field(default=10.0, ge=1e-9, le=2**32 - 1)

    @field_validator("api_key")
    @classmethod
    def _header_key(cls, key: SecretStr) -> SecretStr:
        value = key.get_secret_value()
        if not value or not value.isascii() or not value.isprintable() or " " in value:
            raise ValueError("api_key must contain only visible ASCII characters")
        return key

    @field_validator("json_config")
    @classmethod
    def _setup(cls, options: dict[str, JsonValue] | None) -> dict[str, JsonValue] | None:
        if options is not None:
            delay = options.get("delay_in_frames", 7)
            if not isinstance(delay, int) or not 7 <= delay <= 2**32 - 1:
                raise ValueError("invalid Gradium delay_in_frames")
            language = options.get("language")
            if language is not None and not isinstance(language, str):
                raise ValueError("invalid Gradium language")
        return options


class GradiumSTTProvider(StreamingProvider[GradiumSTTConfig], config=GradiumSTTConfig):
    """Transcribe recordings or keep a microphone connected across turns."""
