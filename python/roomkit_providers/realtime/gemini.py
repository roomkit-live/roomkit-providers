"""Gemini Live speech-to-speech conversations on the Developer API."""

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["GeminiLiveConfig", "GeminiLiveProvider"]


class GeminiLiveConfig(Config, vendor="gemini"):
    """Choose a model and optionally override its WebSocket endpoint."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "gemini-live-1"
    base_url: str | None = Field(default=None, repr=False)
    live_captions: bool = False


class GeminiLiveProvider(Provider[GeminiLiveConfig], config=GeminiLiveConfig):
    """Use Gemini Live 1 or Gemini Live Duplex 1 with a RoomKit realtime channel."""
