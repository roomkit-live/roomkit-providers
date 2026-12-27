"""Self-hosted PersonaPlex speech over a native Ogg Opus stream."""

from pydantic import Field

from ._config import Config
from ._provider import Provider

__all__ = ["PersonaPlexConfig", "PersonaPlexRealtimeProvider"]


class PersonaPlexConfig(Config, vendor="personaplex"):
    """Keep TLS verification enabled. Plain WebSockets are limited to loopback."""

    server_url: str = Field(default="wss://localhost:8998/api/chat", repr=False)
    default_voice_prompt: str = Field(default="NATF2.pt", min_length=1)
    response_end_timeout: float = Field(default=1.0, gt=0)
    seed: int = -1


class PersonaPlexRealtimeProvider(Provider[PersonaPlexConfig], config=PersonaPlexConfig):
    """Send 16 or 24 kHz mono PCM16 and receive 24 kHz speech and captions."""
