"""Python entry points for the native PostgreSQL conversation store."""

from __future__ import annotations

import json
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from contextvars import ContextVar
from typing import Any, Self

import roomkit.store
from pydantic import TypeAdapter
from roomkit.models import RoomEvent

from roomkit_providers import _native

from ._errors import ERRORS
from ._store import _NONE, NativeStore, Store

_REPORT = TypeAdapter(dict[str, Any])
_BOUND: ContextVar[tuple[Store, NativeStore] | None] = ContextVar(
    "postgres_connection", default=None
)


# The SDK supplies a Python telemetry provider. Start spans on the caller's
# task, where the current parent and the application's redaction policy live.
_QUERIES = {
    "bindings": (
        "add_binding",
        "binding_exists",
        "get_binding",
        "list_bindings",
        "remove_binding",
        "update_binding",
    ),
    "events": (
        "add_event",
        "add_event_auto_index",
        "commit_event",
        "delete_event",
        "get_event",
        "get_event_by_idempotency_key",
        "get_event_count",
        "get_thread_summaries",
        "list_events",
        "record_delivery_results",
        "update_event",
        "write_change_target",
    ),
    "participants": (
        "add_participant",
        "delete_participant",
        "get_participant",
        "list_participants",
        "update_participant",
    ),
    "private_state": ("get_private_state", "set_private_state"),
    "rooms": (
        "advance_delivered_index",
        "create_room",
        "delete_room",
        "find_rooms",
        "get_delivered_index",
        "get_room",
        "list_rooms",
        "load_room_context",
        "patch_room_metadata",
        "room_exists",
        "update_room",
        "update_room_if",
    ),
}
_TABLE = {operation: table for table, operations in _QUERIES.items() for operation in operations}


def _json(value: Any) -> Any:
    return json.loads(value) if isinstance(value, str) else value


class PostgresStore(Store):
    """A PostgreSQL store with a native pool. Call init() before the first operation."""

    _logger_name = "roomkit.store.postgres"
    _native: _native._PostgresStore

    def __init__(self, dsn: str | None = None, pool: Any = None) -> None:
        if pool is not None:
            raise TypeError(
                "PostgresStore owns its native pool. Pass a DSN or use PG* settings. "
                "To reuse an asyncpg pool, use roomkit.store.PostgresStore."
            )
        if not hasattr(roomkit.store, "written"):
            raise RuntimeError("PostgresStore requires a RoomKit SDK with roomkit.store.written")
        super().__init__(_native._PostgresStore(dsn))

    async def __aenter__(self) -> Self:
        await self.init()
        return self

    async def __aexit__(self, *exc: object) -> None:
        await self.close()

    async def _call[T](self, method: str, result: TypeAdapter[T], *args: object) -> T:
        telemetry = getattr(self, "_telemetry", None)
        operation = "list_events" if method in ("get_timeline", "get_conversation") else method
        table = _TABLE.get(operation)
        if telemetry is None or table is None:
            return await super()._call(method, result, *args)

        from roomkit.telemetry import Attr, SpanKind, get_current_span

        with telemetry.span(
            SpanKind.STORE_QUERY,
            f"store.{operation}",
            parent_id=get_current_span(),
            attributes={Attr.STORE_OPERATION: operation, Attr.STORE_TABLE: table},
        ):
            return await super()._call(method, result, *args)

    async def init(self, min_size: int = 2, max_size: int = 10) -> None:
        """Open the pool and ensure the schema exists without dropping legacy tables."""
        if min_size < 0:
            raise ValueError("min_size is expected to be greater than or equal to zero")
        if max_size <= 0:
            raise ValueError("max_size is expected to be greater than zero")
        await self._call("init", _NONE, min_size, max_size)

    async def migrate(self, *, dry_run: bool = True, confirm: bool = False) -> dict[str, Any]:
        """Inspect the schema. Replacing a v1 schema requires explicit confirmation."""
        return await self._call("migrate", _REPORT, dry_run, confirm)

    async def dedupe_event_indices(self, *, dry_run: bool = True) -> dict[str, Any]:
        """Inspect or repair duplicate event indices."""
        return await self._call("dedupe_event_indices", _REPORT, dry_run)

    async def drop_legacy_parent_index(self, *, dry_run: bool = True) -> dict[str, Any]:
        """Inspect or drop the obsolete parent index in the selected schema."""
        return await self._call("drop_legacy_parent_index", _REPORT, dry_run)

    def _client(self) -> NativeStore:
        bound = _BOUND.get()
        return bound[1] if bound is not None and bound[0] is self else self._native

    @asynccontextmanager
    async def connection(self) -> AsyncIterator[None]:
        """Share a connection across sequential calls. Each write still commits separately."""
        if self._client() is not self._native:
            yield
            return
        kind, message, connection = await self._native.connection()
        if connection is None:
            raise ERRORS[kind](message)
        token = _BOUND.set((self, connection))
        try:
            yield
        finally:
            _BOUND.reset(token)
            kind, message = await connection.call("release", "[]")
            if kind:
                raise ERRORS[kind](message)

    @staticmethod
    def event_from_row(row: Any) -> RoomEvent:
        """Decode an application's SELECT of the events table, ignoring joined columns."""
        extra = _json(row["source_extra"])
        source = {
            key: row[f"source_{key}"]
            for key in ("channel_id", "channel_type", "direction", "participant_id", "provider")
        }
        source.update(
            raw_payload=extra.get("raw_payload", {}),
            external_id=extra.get("external_id"),
            provider_message_id=extra.get("provider_message_id"),
            verification=extra.get("verification"),
        )
        fields = (
            "id",
            "room_id",
            "type",
            "status",
            "visibility",
            "addressed_to",
            "response_visibility",
            "index",
            "chain_depth",
            "correlation_id",
            "parent_event_id",
            "responds_to",
            "idempotency_key",
            "blocked_by",
            "created_at",
        )
        return RoomEvent.model_validate(
            {
                **{key: row[key] for key in fields},
                "source": source,
                "content": _json(row["content"]),
                "metadata": _json(row["metadata"]),
                "channel_data": _json(row["channel_data"]),
                "delivery_results": _json(row.get("delivery_results")) or {},
            }
        )
