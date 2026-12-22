"""Native document retrieval for RoomKit."""

from __future__ import annotations

import json
from typing import Any

from roomkit.knowledge import KnowledgeResult, KnowledgeSource

from roomkit_providers import _native
from roomkit_providers.store._errors import ERRORS
from roomkit_providers.store._pool import check_sizes, owned_pool
from roomkit_providers.store._store import _bounds

__all__ = ["PostgresKnowledgeSource"]


class PostgresKnowledgeSource(KnowledgeSource):
    """Rank passages by PostgreSQL full-text search in the configured language."""

    def __init__(
        self,
        dsn: str | None = None,
        pool: Any = None,
        *,
        source_name: str = "postgres",
        language: str = "english",
    ) -> None:
        owned_pool(pool, "knowledge", "PostgresKnowledgeSource")
        self._source_name = source_name
        self._native = _native._PostgresKnowledgeSource(dsn, source_name, language)

    @property
    def name(self) -> str:
        return f"PostgresKnowledgeSource({self._source_name})"

    async def init(self, min_size: int = 2, max_size: int = 10) -> None:
        """Open the pool, ensure the document schema exists and check the language."""
        check_sizes(min_size, max_size)
        await self._call("init", min_size, max_size)

    async def close(self) -> None:
        """Close the source's connection pool."""
        await self._call("close")

    async def index(self, content: str, metadata: dict[str, Any] | None = None) -> None:
        """Insert a document or update the one named by event_id or id."""
        await self._call("index", content, metadata)

    async def search(
        self, query: str, *, room_id: str | None = None, limit: int = 5
    ) -> list[KnowledgeResult]:
        """Search all documents or restrict results to a single room."""
        _bounds(limit)
        if limit > (1 << 63) - 1:
            raise ValueError("a document holds a value the database refuses (22000)")
        rows = await self._call("search", query, room_id or None, limit)
        return [KnowledgeResult(**row) for row in rows]

    async def _call(self, method: str, *args: Any) -> Any:
        try:
            payload = json.dumps(args, ensure_ascii=False, allow_nan=False)
            pending = self._native.call(method, payload)
        except (ValueError, TypeError, OverflowError):
            pass
        else:
            kind, message = await pending
            if kind:
                raise ERRORS[kind](message)
            return json.loads(message)
        # A Unicode error can hold the whole document in its exception context.
        raise ValueError("a document holds a value the database refuses (22000)")
