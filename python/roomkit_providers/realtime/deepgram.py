"""Deepgram hosted voice agents over WebSocket."""

from typing import Any

from pydantic import Field, SecretStr, field_validator

from ._config import Config
from ._provider import Provider

__all__ = ["DeepgramAgentConfig", "DeepgramAgentProvider"]


class DeepgramAgentConfig(Config, vendor="deepgram_agent"):
    """Choose the Deepgram agent settings and regional endpoint."""

    api_key: SecretStr = Field(min_length=1, repr=False, exclude=True)
    base_url: str = Field(
        repr=False, default="wss://agent.deepgram.com/v1/agent/converse", min_length=1
    )
    listen_model: str = Field(default="nova-3", min_length=1)
    listen_version: str | None = None
    listen_language: str | None = None
    think_provider: str = Field(default="open_ai", min_length=1)
    think_model: str = Field(default="gpt-4o-mini", min_length=1)
    speak_model: str = Field(default="aura-2-thalia-en", min_length=1)
    speak_language: str | None = None
    speak_provider: dict[str, Any] | None = Field(default=None, repr=False)
    speak_endpoint: dict[str, Any] | None = Field(default=None, repr=False)
    greeting: str | None = None
    keepalive_interval: float = Field(default=8.0, ge=0)
    max_prompt_chars: int | None = Field(default=25_000, ge=1)

    @field_validator("base_url")
    @classmethod
    def _validate_websocket_url(cls, value: str) -> str:
        if not value.startswith(("ws://", "wss://")):
            raise ValueError("base_url must use ws:// or wss://")
        return value

    @field_validator("speak_provider")
    @classmethod
    def _validate_speak_provider(cls, value: dict[str, Any] | None) -> dict[str, Any] | None:
        if value is not None and not value.get("type"):
            raise ValueError("speak_provider must include a 'type' field")
        return value


class DeepgramAgentProvider(Provider[DeepgramAgentConfig], config=DeepgramAgentConfig):
    """Stream microphone PCM, agent speech, transcripts and client tool calls."""
