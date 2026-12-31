"""Gemini voice design and replication with recorded consent."""

from pydantic import Field, SecretStr
from roomkit.voice import CustomVoice

from .. import _process
from ..llm._failure import failing_as_roomkit
from ._config import Config
from ._library import Library

REPLICATION_SAMPLE_RATE = 24000
"""The only rate Google accepts for replication audio."""

CONSENT_STATEMENTS: dict[str, str] = {
    "fr-CA": (
        "Je suis le propriétaire de cette voix et j'autorise Google à utiliser cette voix "
        "pour créer un modèle de voix synthétique."
    ),
    "fr-FR": (
        "Je suis le propriétaire de cette voix et j'autorise Google à utiliser cette voix "
        "pour créer un modèle de voix synthétique."
    ),
    "en-US": (
        "I am the owner of this voice and I consent to Google using this voice to create "
        "a synthetic voice model."
    ),
}
"""What the voice's owner reads, word for word, in the consent recording.

Copied from Google's voice-replication guide on 2026-09-27, which lists the
statement in 30 locales; these are the three RoomKit's users asked for. A
recording that departs from the text is refused."""


class GeminiVoiceLibraryConfig(Config, vendor="gemini", urls=("base_url",), extra="forbid"):
    """Credentials for the account that owns the voices."""

    api_key: SecretStr = Field(exclude=True, repr=False, min_length=1)
    base_url: str = "https://generativelanguage.googleapis.com/v1beta"
    timeout: float = Field(default=120, gt=0, le=4294967295)
    connect_timeout: float = Field(default=5, gt=0, le=4294967295)


class GeminiVoiceLibrary(Library):
    """Manage stored voices and request temporary keys for consented recordings."""

    def __init__(self, config: GeminiVoiceLibraryConfig) -> None:
        super().__init__(config)

    @property
    def supports_design(self) -> bool:
        return True

    async def design_voice(
        self, description: str, *, store: bool = True, name: str | None = None
    ) -> CustomVoice:
        _process.enter()
        if not store:
            raise ValueError("Google requires store=True for designed voices")
        if not description.strip():
            raise ValueError("description must not be empty")
        with failing_as_roomkit():
            return CustomVoice.model_validate_json(await self._native.design(description, name))
