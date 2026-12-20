"""Omnio interactions with audio, typing, interface state and function calls."""

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import InteractiveProvider

__all__ = ["SonioxOmnioConfig", "SonioxOmnioProvider"]


class SonioxOmnioConfig(Config, vendor="soniox"):
    """Use the project key on the server only."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "omnio-v1"
    voice: str = "Maya"
    base_url: str = Field(
        default="wss://interactions-rt.soniox.com/v1/interactions-websocket", repr=False
    )


class SonioxOmnioProvider(InteractiveProvider[SonioxOmnioConfig], config=SonioxOmnioConfig):
    """Each voice session owns a separate interaction."""
