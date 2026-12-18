"""Muse Realtime Voice over Meta Model API."""

from typing import Literal

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["MetaRealtimeConfig", "MetaRealtimeProvider"]


class MetaRealtimeConfig(Config, vendor="meta"):
    """Choose automatic endpointing delay and an optional reasoning backend."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "muse-realtime-voice-1.0"
    base_url: str = Field(default="wss://api.meta.ai/v1/voice/realtime", repr=False)
    endpointing_delay_ms: Literal[200, 400, 600, 800, 1000] = 600
    max_output_tokens: int | None = Field(default=None, gt=0)
    delegation: Literal["DISABLED", "CLIENT", "RESPONSES"] = "DISABLED"
    delegation_instructions: str | None = Field(default=None, repr=False)
    responses_model: str = "muse-ember-1.1"
    web_search: bool = False


class MetaRealtimeProvider(Provider[MetaRealtimeConfig], config=MetaRealtimeConfig):
    """Use 24 kHz input and output. CLIENT delegates to the channel's reasoning backend."""
