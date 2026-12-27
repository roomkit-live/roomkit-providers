"""Grok Realtime speech, with xAI search tools and cumulative input captions."""

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["XAIRealtimeConfig", "XAIRealtimeProvider"]


class XAIRealtimeConfig(Config, vendor="xai"):
    """Choose the voice, transcription model and full WebSocket URL."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "grok-2-audio"
    base_url: str = Field(default="wss://api.x.ai/v1/realtime", repr=False)
    voice: str = "eve"
    transcription_model: str = "grok-2-audio"


class XAIRealtimeProvider(Provider[XAIRealtimeConfig], config=XAIRealtimeConfig):
    """Send microphone PCM and receive one final transcript per user utterance."""
