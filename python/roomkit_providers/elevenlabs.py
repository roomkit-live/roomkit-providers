"""Explicit ElevenLabs agent settings and media jobs."""

import json
from typing import Any

from pydantic import SecretStr

from . import _native, _process
from .llm._failure import failing_as_roomkit

__all__ = ["ElevenLabs"]


class ElevenLabs:
    """Issue one request per call. No automatic retries or background jobs."""

    def __init__(self, api_key: SecretStr | str) -> None:
        self._key = api_key if isinstance(api_key, SecretStr) else SecretStr(api_key)

    async def _request(self, operation: str, **fields: Any) -> dict[str, Any]:
        _process.start()
        with failing_as_roomkit():
            result = await _native.agent_media(
                self._key.get_secret_value(), json.dumps({"operation": operation, **fields})
            )
        data = json.loads(result)
        if not isinstance(data, dict):
            raise ValueError("unexpected ElevenLabs response")
        return data

    async def voice_checks(
        self, agent_id: str, *, synthetic_voice: bool | None = None, human_voice: bool | None = None
    ) -> dict[str, Any]:
        """Change selected checks on a live agent. Omitted checks stay unchanged."""
        return await self._request(
            "voice_checks",
            agent_id=agent_id,
            synthetic_voice=synthetic_voice,
            human_voice=human_voice,
        )

    async def design(self, description: str, *, text: str | None = None) -> dict[str, Any]:
        """Create Voice Design v4 previews without saving them."""
        return await self._request("design", description=description, text=text)

    async def save_voice(
        self, generated_voice_id: str, name: str, description: str
    ) -> dict[str, Any]:
        """Add one preview to the account."""
        return await self._request(
            "save_voice", generated_voice_id=generated_voice_id, name=name, description=description
        )

    async def dub(self, source_url: str, target_language: str) -> dict[str, Any]:
        """Submit an HTTPS recording for Dubbing v2.5."""
        return await self._request("dub", source_url=source_url, target_language=target_language)

    async def dubbing_status(
        self, project_id: str, language_id: str | None = None
    ) -> dict[str, Any]:
        """Read a project or one of its languages."""
        return await self._request("dubbing_status", project_id=project_id, language_id=language_id)

    async def lipsync(self, video_url: str, audio_url: str) -> dict[str, Any]:
        """Submit HTTPS video and audio URLs for synchronization."""
        return await self._request("lipsync", video_url=video_url, audio_url=audio_url)

    async def lipsync_status(self, lipsync_id: str) -> dict[str, Any]:
        """Read the status of a submitted job."""
        return await self._request("lipsync_status", lipsync_id=lipsync_id)
