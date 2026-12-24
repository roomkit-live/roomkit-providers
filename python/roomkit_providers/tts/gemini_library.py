"""Gemini voice design and replication with recorded consent."""

import asyncio
from base64 import b64decode
from pathlib import Path
from urllib.parse import unquote_to_bytes

from pydantic import Field, SecretStr
from roomkit.models import AudioContent
from roomkit.voice import CustomVoice, VoiceLibrary

from .. import _native, _process
from ..llm._failure import failing_as_roomkit
from ._config import Config

VoiceAudio = AudioContent | bytes | Path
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


async def _wav(value: VoiceAudio) -> bytes:
    if isinstance(value, bytes):
        return value
    if isinstance(value, Path):
        return await asyncio.to_thread(value.read_bytes)
    if not value.url.startswith("data:"):
        raise ValueError("Expected WAV bytes, a local path or a data URL")
    header, _, payload = value.url.partition(",")
    if not payload:
        raise ValueError("data URI carries no payload")
    if header.lower().endswith(";base64"):
        data = "".join(payload.split())
        return b64decode(data + "=" * (-len(data) % 4), validate=True)
    return await asyncio.to_thread(unquote_to_bytes, payload)


class GeminiVoiceLibrary(VoiceLibrary):
    """Manage stored voices and request temporary keys for consented recordings."""

    def __init__(self, config: GeminiVoiceLibraryConfig) -> None:
        _process.enter()
        _process.start()
        self._native = _native._VoiceLibrary(config.model_dump_json(), {"api_key": config.api_key})

    @property
    def supports_design(self) -> bool:
        return True

    @property
    def supports_replication(self) -> bool:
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

    async def replicate_voice(
        self,
        sample: VoiceAudio,
        consent: VoiceAudio,
        *,
        store: bool = True,
        name: str | None = None,
    ) -> CustomVoice:
        _process.enter()
        with failing_as_roomkit():
            data = await self._native.replicate(
                await _wav(sample), await _wav(consent), store, name
            )
            return CustomVoice.model_validate_json(data)

    async def get_voice(self, voice_id: str) -> CustomVoice | None:
        _process.enter()
        with failing_as_roomkit():
            voice = await self._native.get(voice_id)
            return None if voice is None else CustomVoice.model_validate_json(voice)

    async def delete_voice(self, voice_id: str) -> None:
        _process.enter()
        with failing_as_roomkit():
            await self._native.delete(voice_id)
