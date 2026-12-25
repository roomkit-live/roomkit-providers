"""OpenAI Realtime sessions over WebSocket."""

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["OpenAIRealtimeConfig", "OpenAIRealtimeProvider"]


class OpenAIRealtimeConfig(Config, vendor="openai"):
    """Select a speech model and optionally override its WebSocket endpoint."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "gpt-realtime-2.1"
    base_url: str | None = Field(default=None, repr=False)


class OpenAIRealtimeProvider(Provider[OpenAIRealtimeConfig], config=OpenAIRealtimeConfig):
    """Use 24 kHz PCM for both sides of a RoomKit Realtime session."""
