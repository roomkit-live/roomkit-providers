"""PostgreSQL bridge tests. Live checks use a private schema on a local test server."""

from __future__ import annotations

import asyncio
import os
import unittest
from collections.abc import AsyncIterator
from contextlib import AsyncExitStack, asynccontextmanager
from urllib.parse import urlsplit
from uuid import uuid4

import roomkit.store
from roomkit.models import ChannelType, EventSource, Room, RoomEvent, TextContent
from roomkit_providers.store import PostgresSchemaError, PostgresStore

_HAS_WRITTEN = hasattr(roomkit.store, "written")
_DSN = os.environ.get("ROOMKIT_TEST_POSTGRES_DSN")


class Construction(unittest.IsolatedAsyncioTestCase):
    def test_never_silently_open_a_second_pool(self) -> None:
        with self.assertRaisesRegex(TypeError, "asyncpg pool"):
            PostgresStore(pool=object())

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
            kit = RoomKit(store=store, telemetry=telemetry)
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
