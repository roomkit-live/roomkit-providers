"""ElevenLabs hosted voice agents over WebSocket."""

from pydantic import Field, SecretStr, field_validator

from ._config import Config
from ._provider import SymmetricPCMProvider

__all__ = ["ElevenLabsRealtimeConfig", "ElevenLabsRealtimeProvider"]


class ElevenLabsRealtimeConfig(Config, vendor="elevenlabs_agent"):
    """Choose the ElevenLabs agent settings and regional endpoint."""

    api_key: SecretStr = Field(min_length=1, repr=False, exclude=True)
    agent_id: str = Field(min_length=1)
    requires_auth: bool = False
    base_url: str = Field(repr=False, default="wss://api.elevenlabs.io", min_length=1)
    tool_timeout_s: float | None = Field(default=None, gt=0)
    response_idle_ms: int = Field(default=800, gt=0)

    @field_validator("base_url")
    @classmethod
    def _validate_websocket_url(cls, value: str) -> str:
        if not value.startswith(("ws://", "wss://")):
            raise ValueError("base_url must use ws:// or wss://")
        return value


class ElevenLabsRealtimeProvider(
    SymmetricPCMProvider[ElevenLabsRealtimeConfig], config=ElevenLabsRealtimeConfig
):
    """Stream microphone PCM, agent speech, transcripts and client tool calls."""
