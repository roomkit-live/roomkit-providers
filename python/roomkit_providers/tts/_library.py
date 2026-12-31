"""Drive a native voice library through RoomKit's contract."""

import asyncio
from base64 import b64decode
from pathlib import Path
from urllib.parse import unquote_to_bytes

from roomkit.models import AudioContent
from roomkit.voice import CustomVoice, VoiceLibrary

from .. import _native, _process
from ..llm._failure import failing_as_roomkit
from ._config import Config

VoiceAudio = AudioContent | bytes | Path


async def _recording(value: VoiceAudio) -> bytes:
    if isinstance(value, bytes):
        return value
    if isinstance(value, Path):
        return await asyncio.to_thread(value.read_bytes)
    if not value.url.startswith("data:"):
        raise ValueError("Expected audio bytes, a local path or a data URL")
    header, _, payload = value.url.partition(",")
    if not payload:
        raise ValueError("data URI carries no payload")
    if header.lower().endswith(";base64"):
        data = "".join(payload.split())
        return b64decode(data + "=" * (-len(data) % 4), validate=True)
    return await asyncio.to_thread(unquote_to_bytes, payload)


class Library(VoiceLibrary):
    """A voice library that replicates voices from a recording."""

    def __init__(self, config: Config) -> None:
        _process.enter()
        _process.start()
        self._native = _native._VoiceLibrary(
            config._vendor,
            config.model_dump_json(),
            {config._key: getattr(config, config._key)},
        )

    @property
    def supports_replication(self) -> bool:
        return True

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
                await _recording(sample), await _recording(consent), store, name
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
