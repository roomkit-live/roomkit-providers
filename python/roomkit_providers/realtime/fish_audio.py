"""Fish Audio Realtime speech-to-speech conversations."""

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["FishAudioRealtimeConfig", "FishAudioRealtimeProvider"]


class FishAudioRealtimeConfig(Config, vendor="fish_audio"):
    """Server-side credentials, WebSocket endpoint and default spoken language."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "realtime-1-mini"
    base_url: str = Field(default="wss://api.fish.audio/v1/realtime", repr=False)
    language: str | None = None


class FishAudioRealtimeProvider(Provider[FishAudioRealtimeConfig], config=FishAudioRealtimeConfig):
    """Use the hosted model with RoomKit's audio, transcript and tool callbacks."""
