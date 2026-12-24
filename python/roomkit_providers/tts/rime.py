"""Rime Coda and Mist v3 synthesis over WebSocket."""

from typing import Literal

from pydantic import Field, SecretStr, field_validator

from ._config import Config
from ._provider import Provider

__all__ = ["RimeTTSConfig", "RimeTTSProvider"]


class RimeTTSConfig(Config, vendor="rime", urls=("websocket_url",), extra="forbid"):
    """Stream one turn within timeout_s, including text input."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: Literal["coda", "mistv3"] = "coda"
    voice_id: str = Field(default="astra", pattern=r"\S")
    language: str = Field(default="en", pattern=r"\S")
    sample_rate: Literal[8000, 16000, 24000, 48000] = 16000
    time_scale_factor: float = Field(default=1, ge=0.4, le=2.5)
    timeout_s: float = Field(default=60.0, ge=1e-9, le=4294967295)
    connect_timeout_s: float = Field(default=10.0, ge=1e-9, le=4294967295)
    websocket_url: str | None = None

    @field_validator("api_key")
    @classmethod
    def _check_key(cls, value: SecretStr) -> SecretStr:
        key = value.get_secret_value()
        if not key or not all("!" <= ch <= "~" for ch in key):
            raise ValueError("Rime requires an ASCII token")
        return value


class RimeTTSProvider(Provider[RimeTTSConfig], config=RimeTTSConfig):
    """Stream complete sentences or incremental input as mono PCM16."""
