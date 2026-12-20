"""Fish Audio Realtime speech-to-speech conversations."""

from typing import Self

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
    local_port: int | None = Field(default=None, ge=1, le=65535)

    @classmethod
    def local(cls, port: int = 8795) -> Self:
        """Connect to fish_duplex on loopback with 24 kHz input and output."""
        return cls(
            api_key=SecretStr(""), base_url=f"ws://127.0.0.1:{port}/v1/realtime", local_port=port
        )


class FishAudioRealtimeProvider(Provider[FishAudioRealtimeConfig], config=FishAudioRealtimeConfig):
    """Use a hosted or local model with RoomKit's audio, transcript and tool callbacks."""
