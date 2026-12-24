"""Grok speech over HTTP and WebSocket."""

from typing import Literal

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["GROK_VOICES", "GrokTTSConfig", "GrokTTSProvider"]

GROK_VOICES = ("eve", "ara", "rex", "sal", "leo")


class GrokTTSConfig(Config, vendor="grok", urls=("ws_url",), extra="forbid"):
    """Choose an output codec and a default built-in or custom voice."""

    api_key: SecretStr = Field(repr=False, exclude=True, min_length=1)
    voice_id: str = Field(default="eve", pattern=r"\S")
    language: str = Field(default="en", pattern=r"\S")
    codec: Literal["pcm", "wav", "mp3", "mulaw", "alaw"] = "pcm"
    sample_rate: int = Field(default=24000, gt=0)
    bit_rate: int = Field(default=128000, gt=0)
    base_url: str = "https://api.x.ai/v1"
    ws_url: str = "wss://api.x.ai/v1/tts"
    timeout: float = Field(default=60, gt=0, allow_inf_nan=False)
    connect_timeout: float = Field(default=5, gt=0, allow_inf_nan=False)


class GrokTTSProvider(Provider[GrokTTSConfig], config=GrokTTSConfig):
    """Return complete clips or stream headerless audio as text arrives."""
