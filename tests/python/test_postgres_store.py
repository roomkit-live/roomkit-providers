"""PostgreSQL bridge tests. Live checks use a private schema on a local test server."""

from __future__ import annotations

import asyncio
import os
import unittest
from collections.abc import AsyncIterator
from contextlib import AsyncExitStack, asynccontextmanager
from urllib.parse import urlsplit
from uuid import uuid4

import roomkit.knowledge
import roomkit.store
from roomkit.models import ChannelType, EventSource, Room, RoomEvent, TextContent
from roomkit_providers.knowledge import PostgresKnowledgeSource
from roomkit_providers.store import PostgresAdvisoryLockManager, PostgresSchemaError, PostgresStore

_HAS_WRITTEN = hasattr(roomkit.store, "written")
_DSN = os.environ.get("ROOMKIT_TEST_POSTGRES_DSN")


class Construction(unittest.IsolatedAsyncioTestCase):
    def test_never_silently_open_a_second_pool(self) -> None:
        for provider in (PostgresStore, PostgresKnowledgeSource, PostgresAdvisoryLockManager):
            with self.subTest(provider=provider), self.assertRaisesRegex(TypeError, "asyncpg pool"):
                provider(pool=object())

    async def test_knowledge_rejects_invalid_configuration_and_use_before_init(self) -> None:
        source = PostgresKnowledgeSource("invalid-private-url", source_name="index")
        self.addAsyncCleanup(source.close)
        self.assertEqual(source.name, "PostgresKnowledgeSource(index)")
        with self.assertRaisesRegex(ValueError, "negative"):
            await source.search("query", limit=-1)
        with self.assertRaisesRegex(RuntimeError, "init"):
            await source.search("query")
        with self.assertRaisesRegex(RuntimeError, "init"):
            await source.index("example")
        with self.assertRaises(ValueError) as caught:
            await source.init()
        self.assertNotIn("private-url", str(caught.exception))

    async def test_lock_requires_tracking_and_initialization(self) -> None:
        if not hasattr(roomkit, "track_host_room_lock"):
            with self.assertRaisesRegex(RuntimeError, "track_host_room_lock"):
                PostgresAdvisoryLockManager()
            return
        locks = PostgresAdvisoryLockManager("invalid-private-url")
        self.addAsyncCleanup(locks.close)
        with self.assertRaisesRegex(RuntimeError, "init"):
            async with locks.locked("room"):
                self.fail("entered before initialization")
        with self.assertRaises(ValueError) as caught:
            await locks.init()
        self.assertNotIn("private-url", str(caught.exception))

    @unittest.skipIf(_HAS_WRITTEN, "the SDK has write validation")
    def test_older_sdk_only_refuses_construction(self) -> None:
        with self.assertRaisesRegex(RuntimeError, r"roomkit\.store\.written"):
            PostgresStore()

    @unittest.skipUnless(_HAS_WRITTEN, "requires roomkit.store.written")
    async def test_uninitialized_and_invalid_options(self) -> None:
        store = PostgresStore("invalid-private-url")
        self.addAsyncCleanup(store.close)
        with self.assertRaisesRegex(RuntimeError, "init"):
            await store.get_room("room")
        with self.assertRaisesRegex(RuntimeError, "init"):
            async with store.connection():
                self.fail("entered without a connection")
        for sizes in ((-1, 1), (1, 0), (2, 1), (1, 1)):
            with self.subTest(sizes=sizes), self.assertRaises(ValueError) as caught:
                await store.init(*sizes)
            self.assertNotIn("private-url", str(caught.exception))


@unittest.skipUnless(_HAS_WRITTEN and _DSN, "requires SDK and ROOMKIT_TEST_POSTGRES_DSN")
class Server(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        import asyncpg

        assert _DSN is not None
        if urlsplit(_DSN).hostname not in {"127.0.0.1", "::1"}:
            self.fail("only a local PostgreSQL test server is supported")
        self.admin = await asyncpg.connect(_DSN)
        self.addAsyncCleanup(self.admin.close)

    @asynccontextmanager
    async def schema(self) -> AsyncIterator[str]:
        assert _DSN is not None
        name = f"rk_{uuid4().hex}"
        await self.admin.execute(f"CREATE SCHEMA {name}")
        try:
            await self.admin.execute(f"SET search_path TO {name}")
            separator = "&" if "?" in _DSN else "?"
            yield f"{_DSN}{separator}options=-csearch_path%3D{name}"
        finally:
            await self.admin.execute("RESET search_path")
            await self.admin.execute(f"DROP SCHEMA {name} CASCADE")

    async def test_conversation_store(self) -> None:
        from roomkit.testing import check_conversation_store

        async with AsyncExitStack() as schemas:

            async def open_store() -> PostgresStore:
                await schemas.aclose()
                dsn = await schemas.enter_async_context(self.schema())
                store = PostgresStore(dsn)
                await store.init(min_size=1, max_size=2)
                return store

            await check_conversation_store(open_store)

    async def test_cross_read_and_maintenance(self) -> None:
        async with self.schema() as dsn:
            async with roomkit.store.PostgresStore(dsn) as original:
                await original.create_room(Room(id="room"))
                message = RoomEvent(
                    room_id="room",
                    source=EventSource(channel_id="sms", channel_type=ChannelType.SMS),
                    content=TextContent(body="Check the mailbox"),
                    addressed_to=[],
                )
                saved = await original.add_event_auto_index("room", message)
            async with PostgresStore(dsn) as native:
                self.assertEqual(await native.get_event(saved.id), saved)
                row = await self.admin.fetchrow(
                    "SELECT *, 1 AS extra FROM events WHERE id=$1", saved.id
                )
                self.assertEqual(native.event_from_row(row), saved)
                self.assertEqual((await native.migrate())["action"], "noop")
                self.assertTrue((await native.dedupe_event_indices())["now_unique"])
                self.assertEqual((await native.drop_legacy_parent_index())["action"], "noop")
                await native.create_room(Room(id="other"))
            async with roomkit.store.PostgresStore(dsn) as reopened:
                self.assertTrue(await reopened.room_exists("other"))

    async def test_no_implicit_migration(self) -> None:
        async with self.schema() as dsn:
            await self.admin.execute(
                "CREATE TABLE rooms (id TEXT PRIMARY KEY, data JSONB NOT NULL)"
            )
            await self.admin.execute("INSERT INTO rooms VALUES ('old', '{}')")
            store = PostgresStore(dsn)
            try:
                with self.assertRaises(PostgresSchemaError):
                    await store.init()
                self.assertEqual((await store.migrate())["action"], "dry_run")
                with self.assertRaises(PostgresSchemaError):
                    await store.migrate(dry_run=False)
                self.assertEqual(await self.admin.fetchval("SELECT id FROM rooms"), "old")
                report = await store.migrate(dry_run=False, confirm=True)
                self.assertEqual(report["action"], "migrated")
            finally:
                await store.close()

    async def test_connection_reentrant_and_returned_after_exception(self) -> None:
        async with self.schema() as dsn, asyncio.timeout(4):
            store = PostgresStore(dsn)
            await store.init(1, 1)
            try:
                with self.assertRaisesRegex(ValueError, "application"):
                    async with store.connection():
                        await store.create_room(Room(id="room"))
                        async with store.connection():
                            self.assertTrue(await store.room_exists("room"))
                        raise ValueError("application")
                self.assertTrue(await store.room_exists("room"))
            finally:
                await store.close()

    async def test_cancel_blocked_call_releases_only_connection(self) -> None:
        async with self.schema() as dsn, asyncio.timeout(8):
            store = PostgresStore(dsn)
            await store.init(1, 1)

            async def read() -> None:
                async with store.connection():
                    await store.get_room("room")

            try:
                async with self.admin.transaction():
                    await self.admin.execute("LOCK TABLE rooms IN ACCESS EXCLUSIVE MODE")
                    task = asyncio.create_task(read())
                    while not await self.admin.fetchval(
                        "SELECT EXISTS (SELECT 1 FROM pg_locks "
                        "WHERE relation='rooms'::regclass AND NOT granted)"
                    ):
                        if task.done():
                            await task
                            self.fail("read did not block")
                        await asyncio.sleep(0.01)
                    task.cancel()
                    with self.assertRaises(asyncio.CancelledError):
                        await task
                self.assertIsNone(await store.get_room("room"))
            finally:
                await store.close()

    async def test_one_checkout_for_entire_block(self) -> None:
        async with self.schema() as dsn, asyncio.timeout(5):
            store = PostgresStore(dsn)
            await store.init(1, 1)
            entered = asyncio.Event()

            async def outside() -> bool:
                await entered.wait()
                return await store.room_exists("room")

            other = asyncio.create_task(outside())
            try:
                async with store.connection():
                    entered.set()
                    await store.create_room(Room(id="room"))
                    self.assertTrue(await store.room_exists("room"))
                    self.assertFalse(other.done())
                self.assertTrue(await other)
            finally:
                other.cancel()
                await asyncio.gather(other, return_exceptions=True)
                await store.close()

    async def test_query_spans_and_failure_redaction(self) -> None:
        from roomkit import RoomAlreadyExistsError, RoomKit
        from roomkit.telemetry import Attr, MockTelemetryProvider, SpanKind

        async with self.schema() as dsn, PostgresStore(dsn) as store:
            telemetry = MockTelemetryProvider()
            locks = PostgresAdvisoryLockManager(dsn)
            await locks.init()
            kit = RoomKit(store=store, lock_manager=locks, telemetry=telemetry)
            try:
                room = Room(id="private-room")
                await store.create_room(room)
                with self.assertRaises(RoomAlreadyExistsError):
                    await store.create_room(room)
                spans = telemetry.get_spans(SpanKind.STORE_QUERY)
                self.assertEqual([s.name for s in spans], ["store.create_room"] * 2)
                self.assertEqual(spans[0].attributes[Attr.STORE_TABLE], "rooms")
                self.assertEqual(spans[1].error_message, "RoomAlreadyExistsError")
            finally:
                await kit.close()

    async def test_unreadable_identity_produces_only_a_safe_warning(self) -> None:
        from roomkit.models import Identity

        async with self.schema() as dsn, PostgresStore(dsn) as store:
            await store.create_identity(
                Identity(id="i1", channel_addresses={"sms": ["private-address"]})
            )
            await self.admin.execute(
                """UPDATE identities SET metadata='["private-content"]' WHERE id='i1'"""
            )
            with self.assertLogs("roomkit.store.postgres", level="WARNING") as logs:
                self.assertIsNone(await store.resolve_identity("sms", "private-address"))
            self.assertIn("i1", str(logs.output))
            self.assertNotIn("private-", str(logs.output))

    async def test_cross_driver_lock_cancellation_and_reentry(self) -> None:
        room = f"room\0{uuid4().hex}"
        original = roomkit.store.PostgresAdvisoryLockManager(_DSN)
        native = PostgresAdvisoryLockManager(_DSN, max_size=1)
        self.addAsyncCleanup(original.close)
        self.addAsyncCleanup(native.close)
        await original.init()
        await native.init()

        async def enter() -> None:
            async with native.locked(room):
                pass

        async with asyncio.timeout(5):
            async with original.locked(room):
                waiter = asyncio.create_task(enter())
                try:
                    while not await self.admin.fetchval(
                        "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype='advisory' "
                        "AND NOT granted AND database=(SELECT oid FROM pg_database "
                        "WHERE datname=current_database()))"
                    ):
                        if waiter.done():
                            await waiter
                            self.fail("the original driver still owns the lock")
                        await asyncio.sleep(0.01)
                finally:
                    waiter.cancel()
                    with self.assertRaises(asyncio.CancelledError):
                        await waiter
                # A cancelled wait must free the only connection, even before unlock.
                async with native.locked("other"):
                    pass
            async with native.locked(room):
                await enter()
                await asyncio.create_task(enter())
            async with original.locked(room):
                pass

    async def test_lock_close_waits_for_holder_and_can_reopen(self) -> None:
        locks = PostgresAdvisoryLockManager(_DSN)
        self.addAsyncCleanup(locks.close)
        await locks.init()
        async with asyncio.timeout(5):
            async with locks.locked("room"):
                closing = asyncio.create_task(locks.close())
                await asyncio.sleep(0)
                self.assertFalse(closing.done())
                with self.assertRaisesRegex(RuntimeError, "closing"):
                    async with locks.locked("other"):
                        self.fail("entered during close")
            await closing
            await locks.close()
            with self.assertRaisesRegex(RuntimeError, "init"):
                async with locks.locked("room"):
                    self.fail("entered a closed manager")
            await locks.init()
            async with locks.locked("room"):
                pass

    async def test_kit_shutdown_releases_a_lock_still_held(self) -> None:
        from roomkit import RoomKit

        locks = PostgresAdvisoryLockManager(_DSN)
        other = roomkit.store.PostgresAdvisoryLockManager(_DSN)
        self.addAsyncCleanup(locks.close)
        self.addAsyncCleanup(other.close)
        await locks.init()
        await other.init()
        kit = RoomKit(lock_manager=locks)
        room = uuid4().hex
        async with asyncio.timeout(5), locks.locked(room):
            await kit.close()
            async with other.locked(room):
                pass

    async def test_knowledge_cross_read_room_scope_and_reindex(self) -> None:
        async with self.schema() as dsn, AsyncExitStack() as stack:
            source = PostgresKnowledgeSource(dsn, source_name="desk")
            original = roomkit.knowledge.PostgresKnowledgeSource(dsn)
            for backend in (source, original):
                stack.push_async_callback(backend.close)
                await backend.init(1, 1)
            metadata = {"id": "a", "room_id": "first", "tags": ["faq", "staff"]}
            await source.index("Refunds take five days.", metadata)
            await original.index("Refunds take ten days.", {"id": "b", "room_id": "second"})
            await source.index("Refunds by mail.")
            hits = await source.search("refund", room_id="first")
            self.assertEqual(hits, await original.search("refund", room_id="first"))
            self.assertEqual(len(hits), 1)
            self.assertIsInstance(hits[0], roomkit.knowledge.KnowledgeResult)
            self.assertEqual(hits[0].source, "desk")
            self.assertEqual(hits[0].metadata, metadata)
            self.assertGreater(hits[0].score, 0)
            self.assertEqual(len(await source.search("refund")), 3)
            self.assertEqual(len(await source.search("refund", limit=1)), 1)
            self.assertEqual(await source.search("refund", limit=0), [])
            other = await source.search("refund", room_id="second")
            self.assertEqual([hit.content for hit in other], ["Refunds take ten days."])
            await source.index("Shipping takes a week.", metadata)
            self.assertEqual(await source.search("refund", room_id="first"), [])
            self.assertEqual(len(await original.search("shipping", room_id="first")), 1)

    async def test_knowledge_refusals_withhold_the_document(self) -> None:
        async with self.schema() as dsn, AsyncExitStack() as stack:
            unknown = PostgresKnowledgeSource(dsn, language="unknown_language")
            stack.push_async_callback(unknown.close)
            with self.assertRaisesRegex(ValueError, "text search configuration"):
                await unknown.init()
            source = PostgresKnowledgeSource(dsn)
            stack.push_async_callback(source.close)
            await source.init()
            for value in ("private\x00value", "private\ud800value"):
                with self.assertRaisesRegex(ValueError, r"22[A-Z0-9]{3}") as caught:
                    await source.index("private content", {"note": value})
                self.assertNotIn("private", str(caught.exception))
                self.assertIsNone(caught.exception.__context__)
                self.assertIsNone(caught.exception.__cause__)
                with self.assertRaisesRegex(ValueError, r"22[A-Z0-9]{3}") as caught:
                    await source.search(value)
                self.assertNotIn("private", str(caught.exception))
                self.assertIsNone(caught.exception.__context__)
                self.assertIsNone(caught.exception.__cause__)
            with self.assertRaisesRegex(ValueError, "22000"):
                await source.search("private", limit=1 << 80)
            with self.assertRaisesRegex(ValueError, "22000"):
                await source.index("private content", {"id": 123})
            self.assertEqual(await source.search("private"), [])
