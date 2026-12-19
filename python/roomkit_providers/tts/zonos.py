"""Speech from a ZONOS3 Mini server shared with Voice Studio."""

from typing import Literal

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["ZonosTTSConfig", "ZonosTTSProvider"]


class ZonosTTSConfig(Config, vendor="zonos"):
    """Set a server root and a speaker ID returned by list_voices().

    The language controls text normalization independently of the voice.
    A session ID makes cached speakers in that session visible alongside
    the server presets. Unset synthesis controls use server defaults.
    """

    base_url: str = "http://127.0.0.1:1919"
    access_token: SecretStr | None = None
    session_id: SecretStr | None = None
    language: str = "en-US"
    voice: str | None = None
    speaker_mode: Literal["embedding", "reference"] | None = None
    speaking_rate_bucket: int | None = Field(default=None, ge=0, le=29)
    silence_prefill_frames: int | None = Field(default=None, ge=0, le=30)
    seed: int | None = Field(default=None, ge=0, le=4294967295)


class ZonosTTSProvider(Provider[ZonosTTSConfig], config=ZonosTTSConfig):
    """Stream mono PCM16 at 44.1 kHz or return a complete WAV clip."""
