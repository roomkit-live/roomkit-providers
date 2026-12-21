"""Exercise the installed Python binding against the public store contract."""

from __future__ import annotations

import sqlite3
import tempfile
import unittest
from contextlib import closing
from datetime import UTC, datetime
from pathlib import Path

import roomkit.store
from roomkit.models import (
    ChannelBinding,
    ChannelType,
    EventSource,
    Identity,
    Room,
    RoomEvent,
    TextContent,
)
from roomkit_providers.store import SQLiteSchemaError, SQLiteStore

_HAS_WRITTEN = hasattr(roomkit.store, "written")


class StoreCompatibility(unittest.TestCase):
    @unittest.skipIf(_HAS_WRITTEN, "the SDK has store write validation")
    def test_older_sdk_only_refuses_construction(self) -> None:
        with self.assertRaisesRegex(RuntimeError, r"roomkit\.store\.written"):
            SQLiteStore(":memory:")


def _message() -> RoomEvent:
    return RoomEvent(
        room_id="room",
        source=EventSource(channel_id="sms", channel_type=ChannelType.SMS),
        content=TextContent(body="Check the mailbox"),
    )


@unittest.skipUnless(_HAS_WRITTEN, "requires roomkit.store.written")
class SQLiteContract(unittest.IsolatedAsyncioTestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "conversation.db"

    async def test_conversation_store(self) -> None:
        from roomkit.testing import check_conversation_store

        async def open_store() -> SQLiteStore:
            return SQLiteStore(":memory:")

        await check_conversation_store(open_store)

    async def test_file_shared_with_the_sdk_across_restarts(self) -> None:
        original = roomkit.store.SQLiteStore(str(self.path))
        try:
            await original.create_room(Room(id="room"))
            root = await original.add_event_auto_index("room", _message())
        finally:
            await original.close()

        native = SQLiteStore(self.path)
        try:
            self.assertEqual(await native.get_event(root.id), root)
            self.assertEqual(await native.search_events("mailbox", room_id="room"), [root])
            await native.add_binding(
                ChannelBinding(
                    room_id="room",
                    channel_type=ChannelType.SMS,
                    channel_id="sms",
                    participant_id="person",
                )
            )
            self.assertEqual(await native.find_room_id_by_channel("sms"), "room")
            self.assertEqual(await native.find_latest_room("person"), await native.get_room("room"))
            self.assertEqual(await native.get_timeline("room"), [root])
            self.assertEqual(await native.get_unread_count("room", "sms"), 1)
            self.assertEqual(await native.list_verifications_in_force(), [])
            at = datetime(2026, 6, 12, 7, 8, 9, 48439, tzinfo=UTC)
            reply = await native.add_event_auto_index(
                "room", _message().model_copy(update={"parent_event_id": root.id, "created_at": at})
            )
            summaries = await native.get_thread_summaries("room", [root.id])
            self.assertEqual(summaries[root.id].last_reply_at, at)
        finally:
            await native.close()

        reopened = roomkit.store.SQLiteStore(str(self.path))
        try:
            self.assertEqual(await reopened.get_event(reply.id), reply)
        finally:
            await reopened.close()

    async def test_refusal_before_serialization_leaves_no_event(self) -> None:
        store = SQLiteStore(self.path)
        self.addAsyncCleanup(store.close)
        await store.create_room(Room(id="room"))
        bad = _message().model_copy(update={"metadata": {"number": float("nan")}})
        with self.assertRaises(ValueError):
            await store.commit_event("room", bad)
        self.assertEqual(await store.get_timeline("room"), [])
        with self.assertRaisesRegex(ValueError, "limit must not be negative"):
            await store.search_events("mailbox", limit=-1)

    async def test_unreadable_identity_logs_only_the_id(self) -> None:
        store = SQLiteStore(self.path)
        try:
            await store.create_identity(
                Identity(id="i1", channel_addresses={"sms": ["private-address"]})
            )
        finally:
            await store.close()
        with closing(sqlite3.connect(self.path)) as db:
            db.execute("UPDATE identities SET data = 'private-content' WHERE id = 'i1'")
            db.commit()
        reopened = SQLiteStore(self.path)
        self.addAsyncCleanup(reopened.close)
        with self.assertLogs("roomkit.store.sqlite", level="WARNING") as logs:
            self.assertIsNone(await reopened.resolve_identity("sms", "private-address"))
        self.assertIn("i1", str(logs.output))
        self.assertNotIn("private-", str(logs.output))

    async def test_invalid_lookup_does_not_expose_the_address(self) -> None:
        store = SQLiteStore(":memory:")
        self.addAsyncCleanup(store.close)
        with self.assertRaisesRegex(ValueError, "an identity") as caught:
            await store.resolve_identity("sms", "private-address\ud800")
        self.assertNotIn("private-address", str(caught.exception))
        self.assertIsNone(caught.exception.__context__)

    async def test_unknown_schema_is_untouched(self) -> None:
        for version in (11, 99):
            with self.subTest(version=version):
                with closing(sqlite3.connect(self.path)) as db:
                    db.execute(f"PRAGMA user_version={version}")
                store = SQLiteStore(self.path)
                try:
                    with self.assertRaises(SQLiteSchemaError):
                        await store.list_rooms()
                finally:
                    await store.close()
                with closing(sqlite3.connect(self.path)) as db:
                    self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (version,))
