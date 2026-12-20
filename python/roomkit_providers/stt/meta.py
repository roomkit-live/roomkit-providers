"""Live and batch recognition with Muse Voice Transcribe."""

from __future__ import annotations

from typing import Literal

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["MetaSttConfig", "MetaSttProvider"]


class MetaSttConfig(Config, vendor="meta"):
    """Language hints use the service's full names, e.g. French."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "muse-voice-transcribe-1.0"
    mode: Literal["ENDPOINTING", "PUSH_TO_TALK", "DIARIZATION"] = "ENDPOINTING"
    keywords: list[str] = Field(default_factory=list, repr=False)
    language_bias: list[str] = Field(default_factory=list)
    base_url: str = Field(default="https://api.meta.ai/v1", repr=False)
    realtime_url: str = Field(default="wss://api.meta.ai/v1/asr/realtime", repr=False)
    timeout_s: int = Field(default=60, gt=0)
    handshake_timeout_s: int = Field(default=10, gt=0)


class MetaSttProvider(StreamingProvider[MetaSttConfig], config=MetaSttConfig):
    """Send a PCM passage or stream audio while receiving partial and final turns."""
