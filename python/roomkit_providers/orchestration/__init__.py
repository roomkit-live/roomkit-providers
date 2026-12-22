"""Redis status history and cross-process notifications."""

from __future__ import annotations

import asyncio
from typing import Any

from roomkit.orchestration import StatusBackend, StatusCallback, StatusEntry

from roomkit_providers import _native
from roomkit_providers._redis import Listener, owned_client, result

__all__ = ["RedisStatusBackend"]


class RedisStatusBackend(StatusBackend):
    """Keep shared history and deliver live notifications to local subscribers."""

    def __init__(
        self,
        url: str = "redis://localhost:6379",
        *,
        client: Any = None,
        key_prefix: str = "roomkit:status",
        max_entries: int = 500,
    ) -> None:
        owned_client(client, "roomkit.orchestration.RedisStatusBackend")
        self._native = _native._RedisStatus(url, key_prefix, max_entries)
        self._subscribers: list[Listener[StatusEntry]] = []
        self._lock = asyncio.Lock()
        self._closed = False

    async def publish(self, entry: StatusEntry) -> None:
        if not self._closed:
            await result(self._native.publish(entry.model_dump_json()))

    async def recent(
        self, n: int, *, agent_id: str | None = None, status: str | None = None
    ) -> list[StatusEntry]:
        rows = await result(self._native.recent(max(n, 0), agent_id, status))
        return [StatusEntry.model_validate_json(row) for row in rows[-n:]]

    async def subscribe(self, callback: StatusCallback) -> None:
        async with self._lock:
            if self._closed:
                raise RuntimeError("RedisStatusBackend is closed")
            source = await result(self._native.subscribe())
            self._subscribers.append(Listener(source, callback, StatusEntry.model_validate_json))

    async def unsubscribe(self, callback: StatusCallback) -> None:
        async with self._lock:
            for sub in self._subscribers:
                if sub.callback == callback:
                    self._subscribers.remove(sub)
                    break
            else:
                return
        await sub.stop()

    async def close(self) -> None:
        async with self._lock:
            if self._closed:
                return
            self._closed = True
            pending, self._subscribers = self._subscribers, []
        await result(self._native.close())
        for sub in pending:
            await sub.stop()
