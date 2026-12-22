"""Live and batch recognition with Muse Voice Transcribe."""

from __future__ import annotations

from typing import ClassVar, Literal

from pydantic import Field, SecretStr, field_validator

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["MetaSttConfig", "MetaSttProvider"]


class MetaSttConfig(Config, vendor="meta"):
    """Language hints use the service's full names, e.g. French."""

    _service_name: ClassVar[str] = "MetaSTT"
    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "muse-voice-transcribe-1.0"
    mode: Literal["ENDPOINTING", "PUSH_TO_TALK", "DIARIZATION"] = "ENDPOINTING"
    keywords: list[str] = Field(default_factory=list, repr=False)
    language_bias: list[str] = Field(default_factory=list)
    base_url: str = Field(default="https://api.meta.ai/v1", repr=False)
    realtime_url: str = Field(default="wss://api.meta.ai/v1/asr/realtime", repr=False)
    timeout_s: int = Field(default=60, gt=0)
    handshake_timeout_s: int = Field(default=10, gt=0)

    @field_validator("api_key")
    @classmethod
    def _header_key(cls, key: SecretStr) -> SecretStr:
        raw = key.get_secret_value()
        if not raw or not raw.isascii() or not raw.isprintable() or " " in raw:
            raise ValueError(
                "api_key must be nonempty and contain no spaces or non-ASCII characters"
            )
        return key

    @field_validator("language_bias")
    @classmethod
    def _languages(cls, hints: list[str]) -> list[str]:
        if not cls.supported_languages().issuperset(hints):
            raise ValueError("language_bias takes supported language names such as English")
        return hints


class MetaSttProvider(StreamingProvider[MetaSttConfig], config=MetaSttConfig):
    """Send a PCM passage or stream audio while receiving partial and final turns."""
