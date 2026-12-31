"""Voices cloned from a recording with Qwen Audio on QwenCloud."""

from pydantic import Field, SecretStr

from ._config import Config
from ._library import Library

__all__ = ["QwenVoiceLibrary", "QwenVoiceLibraryConfig"]


class QwenVoiceLibraryConfig(Config, vendor="qwen_audio", extra="forbid"):
    """The account that owns the voices and the model that speaks with them.

    A voice works with its ``target_model`` only, ``qwen-audio-4-tts`` or
    ``qwen-audio-4-live``, and stays in its region. The service does not
    verify consent. Set ``consent_established`` to declare that each person
    whose voice you clone gave theirs outside of this library: cloning is
    refused without it. A new voice is reviewed by the service, for which
    ``replicate_voice`` waits up to ``ready_timeout_s``.
    """

    api_key: SecretStr = Field(exclude=True, repr=False, min_length=1)
    region: str = Field(default="ap-southeast-1", pattern=r"^[a-z0-9-]+$")
    base_url: str | None = None
    target_model: str = Field(default="qwen-audio-4-tts", pattern=r"\S")
    consent_established: bool = False
    ready_timeout_s: float = Field(default=30.0, ge=0, le=4294967295)
    timeout_s: float = Field(default=60.0, ge=1e-9, le=4294967295)
    connect_timeout_s: float = Field(default=10.0, ge=1e-9, le=4294967295)


class QwenVoiceLibrary(Library):
    """Clone a voice, then find it by its ID or delete it."""

    def __init__(self, config: QwenVoiceLibraryConfig) -> None:
        super().__init__(config)
