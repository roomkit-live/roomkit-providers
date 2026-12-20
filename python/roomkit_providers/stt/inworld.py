"""Inworld STT 1.5 with continuous server turn detection."""

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["InworldSTTConfig", "InworldSTTProvider"]


class InworldSTTConfig(Config, vendor="inworld"):
    """Use the already encoded credential from the Inworld Portal."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "inworld/inworld-stt-1.5"
    language: str | None = None
    prompts: list[str] = Field(default_factory=list, max_length=100, repr=False)
    end_of_turn_confidence_threshold: float | None = Field(default=None, ge=0, le=1)


class InworldSTTProvider(StreamingProvider[InworldSTTConfig], config=InworldSTTConfig):
    """Recognize a PCM clip or stream multiple turns over one connection."""
