"""Rime Prism conversations with server turn detection and client tools."""

from typing import Literal

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["RimeRealtimeConfig", "RimeRealtimeProvider"]


class RimeRealtimeConfig(Config, vendor="rime"):
    """Send mono PCM16 at 16 kHz and receive 24 kHz speech."""

    api_key: SecretStr = Field(min_length=1, repr=False, exclude=True)
    voice_id: Literal["astra", "aurora", "brando", "wawona"] = "astra"
    websocket_url: str = Field(default="wss://prism.api.rime.ai/v1/realtime", repr=False)
    timeout_s: float = Field(default=10.0, gt=0)
    interrupt_response: bool = True
    eagerness: Literal["auto", "low", "medium", "high"] = "auto"
    end_of_turn_timeout_ms: int = Field(default=5000, ge=1000, le=10000)


class RimeRealtimeProvider(Provider[RimeRealtimeConfig], config=RimeRealtimeConfig):
    """Stream Prism turns and acknowledge typed input and playback truncation."""
