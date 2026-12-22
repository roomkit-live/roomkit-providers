"""Reentrant room locks on a native PostgreSQL pool."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncGenerator
from contextlib import asynccontextmanager
from typing import Any

import roomkit

from roomkit_providers import _native

from ._errors import ERRORS
from ._pool import check_sizes, owned_pool


def _check(result: tuple[str, str]) -> None:
    kind, message = result
    if kind:
        raise ERRORS[kind](message)


class PostgresAdvisoryLockManager(roomkit.RoomLockManager):
    """Serialize work across processes on a pool separate from the query pool."""

    def __init__(
        self,
        dsn: str | None = None,
        *,
        pool: Any = None,
        min_size: int = 1,
        max_size: int = 10,
    ) -> None:
        owned_pool(pool, "store", "PostgresAdvisoryLockManager")
        if not hasattr(roomkit, "track_host_room_lock"):
            raise RuntimeError("PostgresAdvisoryLockManager requires roomkit.track_host_room_lock")
        check_sizes(min_size, max_size)
        self._native = _native._PostgresAdvisoryLockManager(dsn, min_size, max_size)
        self._closing = 0
        self._active: set[asyncio.Future[None]] = set()

    async def init(self) -> None:
        """Open a dedicated pool. Each concurrent room needs one connection."""
        _check(await self._native.init())

    async def close(self) -> None:
        """Allow pending operations to leave their critical sections before closing."""
        self._closing += 1
        try:
            while self._active:
                await asyncio.wait(self._active)
            await self._close_bounded()
        finally:
            self._closing -= 1

    async def _close_bounded(self) -> None:
        # RoomKit shutdown gives outstanding locks the native one-second grace period.
        _check(await self._native.close())

    @asynccontextmanager
    async def locked(self, room_id: str) -> AsyncGenerator[None, None]:
        """Hold the room lock across the block, including child tasks that inherit its context."""
        async with roomkit.track_host_room_lock(self, room_id, self._acquire(room_id)):
            yield

    @asynccontextmanager
    async def _acquire(self, room_id: str) -> AsyncGenerator[None, None]:
        if self._closing:
            raise RuntimeError("Postgres advisory lock manager is closing")
        done: asyncio.Future[None] = asyncio.get_running_loop().create_future()
        self._active.add(done)
        try:
            kind, message, guard = await self._native.acquire(room_id)
            if guard is None:
                raise ERRORS[kind](message)
            try:
                yield
            finally:
                _check(await guard.release())
        finally:
            self._active.remove(done)
            done.set_result(None)
