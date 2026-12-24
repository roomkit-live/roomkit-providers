"""Voxtral speech synthesis with live and offline voice lists."""

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["VoxtralTTSConfig", "VoxtralTTSProvider"]


class VoxtralTTSConfig(Config, vendor="voxtral", urls=("base_url",), extra="forbid"):
    """Choose a preset or account voice. Timeouts are in seconds."""

    api_key: SecretStr = Field(repr=False, exclude=True, min_length=1)
    model: str = "voxtral-mini-tts-3"
    voice: str = "voice_478"
    expressiveness: float | None = Field(default=None, ge=1.0, allow_inf_nan=False)
    base_url: str = "https://api.mistral.ai"
    timeout: float = Field(default=60.0, gt=0, allow_inf_nan=False)
    connect_timeout: float = Field(default=5.0, gt=0, allow_inf_nan=False)


class VoxtralTTSProvider(Provider[VoxtralTTSConfig], config=VoxtralTTSConfig):
    """Convert streamed float audio to PCM16 and report truncated responses."""
