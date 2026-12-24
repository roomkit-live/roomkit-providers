"""Hosted Vui speech synthesis."""

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["FluxionsTTSConfig", "FluxionsTTSProvider"]


class FluxionsTTSConfig(Config, vendor="fluxions", urls=("base_url",), extra="forbid"):
    """Use a hosted short name or a full voice ID. Timeouts are in seconds."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    voice: str = "maeve"
    temperature: float | None = Field(default=None, allow_inf_nan=False)
    max_secs: float | None = Field(default=None, gt=0, allow_inf_nan=False)
    verify_chunks: bool = False
    base_url: str = "https://api.fluxions.ai"
    timeout: float = Field(default=60.0, gt=0, allow_inf_nan=False)
    connect_timeout: float = Field(default=5.0, gt=0, allow_inf_nan=False)


class FluxionsTTSProvider(Provider[FluxionsTTSConfig], config=FluxionsTTSConfig):
    """Resolve hosted and custom voice IDs and stream 24 kHz mono PCM16."""
