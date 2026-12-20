"""Omnio interactions with audio, typing, interface state and function calls."""

from pydantic import Field, SecretStr
from roomkit.voice import VoiceSession

from ._config import Config
from ._provider import Provider

__all__ = ["SonioxOmnioConfig", "SonioxOmnioProvider"]


class SonioxOmnioConfig(Config, vendor="soniox"):
    """Use the project key on the server only."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "omnio-v1"
    voice: str = "Maya"
    base_url: str = Field(
        default="wss://interactions-rt.soniox.com/v1/interactions-websocket", repr=False
    )


class SonioxOmnioProvider(Provider[SonioxOmnioConfig], config=SonioxOmnioConfig):
    """Each voice session owns a separate interaction."""

    async def set_state(self, session: VoiceSession, name: str, content: str | None) -> None:
        """Replace a named piece of application state, or clear it with None."""
        await self.reconfigure(
            session, provider_config={"state": {"name": name, "content": content}}
        )

    async def user_event(self, session: VoiceSession, content: str) -> None:
        """Inform the model of a click or other user-initiated action."""
        await self.reconfigure(session, provider_config={"user_event": content})
