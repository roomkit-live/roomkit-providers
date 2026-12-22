"""Native storage for RoomKit conversations."""

from __future__ import annotations

from pathlib import Path

import roomkit.store
from roomkit.models import RoomEvent

from roomkit_providers import _native

from ._errors import PostgresSchemaError, SQLiteSchemaError
from ._lock import PostgresAdvisoryLockManager
from ._postgres import PostgresStore
from ._store import _ROOM_EVENTS, _bounds
from ._store import Store as _Store

__all__ = [
    "PostgresAdvisoryLockManager",
    "PostgresSchemaError",
    "PostgresStore",
    "SQLiteSchemaError",
    "SQLiteStore",
]


class SQLiteStore(_Store):
    """A SQLite database opened on first use. Await close() when finished.

    Use a path to persist across restarts or ":memory:" for an isolated store.
    """

    def __init__(self, path: str | Path = "roomkit.db") -> None:
        if not hasattr(roomkit.store, "written"):
            raise RuntimeError("SQLiteStore requires a RoomKit SDK with roomkit.store.written")
        super().__init__(_native._SQLiteStore(path))

    async def search_events(
        self, query: str, *, room_id: str | None = None, limit: int = 20
    ) -> list[RoomEvent]:
        """Search visible event text in the selected room or across rooms."""
        _bounds(limit)
        return await self._call("search_events", _ROOM_EVENTS, query, room_id, limit)
