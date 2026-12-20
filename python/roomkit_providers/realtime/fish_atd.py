"""Streaming turn detection using a local Fish Realtime1-Mini-ATD server."""

from __future__ import annotations

import json
from typing import Any, Self

from .. import _native, _process
from ..llm._failure import failing_as_roomkit

__all__ = ["FishAtd"]


class FishAtd:
    """Use one connection per caller. Read ticks concurrently with audio submission."""

    def __init__(self, port: int = 9300) -> None:
        self._port = port
        self._session: _native._FishAtd | None = None

    async def __aenter__(self) -> Self:
        if self._session is not None:
            raise RuntimeError("already connected")
        _process.start()
        with failing_as_roomkit():
            self._session = await _native._FishAtd.connect(self._port)
        return self

    async def __aexit__(self, *args: object) -> None:
        await self.close()

    def _active(self) -> _native._FishAtd:
        _process.enter()
        if self._session is None:
            raise RuntimeError("use async with FishAtd()")
        return self._session

    async def audio(self, pcm: bytes) -> None:
        """Send continuous mono, little-endian 16 kHz PCM16, including silence."""
        with failing_as_roomkit():
            await self._active().audio(pcm)

    async def playing(self, value: bool) -> None:
        """Signal the start or end of actual assistant playback."""
        with failing_as_roomkit():
            await self._active().playing(value)

    async def next_tick(self) -> dict[str, Any] | None:
        """Read the next 320 ms decision with ordered events, or None on local close."""
        with failing_as_roomkit():
            data = await self._active().next_tick()
        return None if data is None else json.loads(data)

    async def close(self) -> None:
        """End this call and release any waiting reader."""
        if self._session is not None:
            session, self._session = self._active(), None
            with failing_as_roomkit():
                await session.close()
