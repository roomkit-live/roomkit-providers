"""Amazon Nova 2.5 Sonic speech-to-speech conversations on Amazon Bedrock."""

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["NovaSonicConfig", "NovaSonicProvider"]


class NovaSonicConfig(Config, vendor="bedrock"):
    """Explicit AWS credentials and the region that processes the audio."""

    access_key_id: SecretStr = Field(repr=False, exclude=True)
    secret_access_key: SecretStr = Field(repr=False, exclude=True)
    session_token: SecretStr | None = Field(default=None, repr=False, exclude=True)
    region: str = "us-east-1"


class NovaSonicProvider(Provider[NovaSonicConfig], config=NovaSonicConfig):
    """Stream voice, transcripts and tool calls over signed Bedrock sessions."""
