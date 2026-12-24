"""Microsoft Azure Speech synthesis with MAI and Neural voices."""

from re import match
from typing import Literal, Self
from urllib.parse import urlsplit

from pydantic import Field, SecretStr, model_validator

from ._config import Config
from ._provider import Provider

__all__ = ["AzureSpeechTTSConfig", "AzureSpeechTTSProvider"]


class AzureSpeechTTSConfig(Config, vendor="azure_speech", urls=("endpoint",), extra="forbid"):
    """Select a region or a complete synthesis URL. Timeouts are in seconds."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    region: str | None = Field(default=None, pattern=r"^[a-z0-9]+$")
    endpoint: str | None = None
    voice: str = "en-US-Harper:MAI-Voice-2.1-Flash"
    language: str | None = Field(default=None, pattern=r"^[A-Za-z]{2,3}(-[A-Za-z0-9]{2,8})*$")
    style: str | None = None
    rate: str | None = Field(
        default=None,
        pattern=(
            r"^(?:[+-]?[0-9]{1,3}(?:\.[0-9]+)?%|[0-9](?:\.[0-9]+)?"
            r"|x-slow|slow|medium|fast|x-fast|default)$"
        ),
    )
    sample_rate: Literal[8000, 16000, 22050, 24000, 44100, 48000] = 24000
    timeout: float = Field(default=30.0, gt=0, allow_inf_nan=False)
    connect_timeout: float = Field(default=5.0, gt=0, allow_inf_nan=False)

    @model_validator(mode="after")
    def _validate(self) -> Self:
        if (self.endpoint is None) == (self.region is None):
            raise ValueError("set exactly one of region and endpoint")
        if self.endpoint is not None:
            try:
                url = urlsplit(self.endpoint)
                _ = url.port
            except ValueError:
                raise ValueError("invalid speech endpoint") from None
            local = url.hostname in {"localhost", "127.0.0.1", "::1"}
            if (
                not url.hostname
                or url.username is not None
                or url.fragment
                or not (url.scheme == "https" or (local and url.scheme == "http"))
            ):
                raise ValueError("endpoint must use https without credentials or fragments")
        if not self.language and not match(r"^[a-z]{2,3}-[A-Z]{2}-", self.voice):
            raise ValueError("voice names no locale, set language")
        key = self.api_key.get_secret_value()
        if not key or not all(33 <= ord(char) <= 126 for char in key):
            raise ValueError("api_key must contain printable non-space ASCII characters")
        return self


class AzureSpeechTTSProvider(Provider[AzureSpeechTTSConfig], config=AzureSpeechTTSConfig):
    """Render literal text as streamed PCM16 or a complete WAV clip."""
