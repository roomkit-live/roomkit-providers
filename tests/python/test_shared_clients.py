"""The SDK compatibility imports borrow clients. Native providers own theirs."""

from __future__ import annotations

import importlib
import os
import sys
import unittest
from unittest.mock import AsyncMock, MagicMock, patch

import roomkit.store
from roomkit_copies import definitions
from roomkit_providers._shared import _rules
from roomkit_providers._shared.delivery import RedisDeliveryBackend
from roomkit_providers._shared.knowledge import PostgresKnowledgeSource
from roomkit_providers._shared.postgres import PostgresSchemaError, PostgresStore
from roomkit_providers._shared.postgres_lock import PostgresAdvisoryLockManager
from roomkit_providers._shared.postgres_schema import SCHEMA, SCHEMA_VERSION
from roomkit_providers._shared.realtime import RedisRealtimeBackend
from roomkit_providers._shared.status import RedisStatusBackend
from roomkit_providers._shared.turns import RedisTurnBackend
from roomkit_providers.store import PostgresSchemaError as NativeSchemaError

_DSN = os.environ.get("ROOMKIT_TEST_POSTGRES_DSN")
_URL = os.environ.get("ROOMKIT_TEST_REDIS_URL")


class SharedClientsTests(unittest.IsolatedAsyncioTestCase):
    @unittest.skipUnless(hasattr(roomkit.store, "written"), "requires the SDK with shared adapters")
    def test_borrowed_client_rules_match_the_sdk(self) -> None:
        # The SDK calls the same rules on its in-memory and distributed paths.
        originals = {}
        for name in (
            "store.base",
            "models._time",
            "models.participant",
            "models.store_filter",
            "telemetry.base",
            "delivery.base",
            "turns._distributed_beat",
            "turns._distributed_inbox",
        ):
            originals.update(definitions(importlib.import_module(f"roomkit.{name}")))
        for name, body in definitions(_rules).items():
            if name != "refuse_unkept":  # Delegates to the public written.texts function.
                with self.subTest(name=name):
                    self.assertEqual(body, originals[name])

    def test_same_schema_and_error_on_both_paths(self) -> None:
        self.assertIs(PostgresSchemaError, NativeSchemaError)
        self.assertEqual(SCHEMA_VERSION, 2)
        self.assertIn("CREATE TABLE IF NOT EXISTS rooms", SCHEMA)
        self.assertNotIn("DROP TABLE", SCHEMA)

    async def test_close_does_not_release_the_applications_pool(self) -> None:
        pool = AsyncMock()
        driver = MagicMock()
        with patch.dict(sys.modules, asyncpg=driver):
            for provider in (PostgresStore, PostgresAdvisoryLockManager, PostgresKnowledgeSource):
                with self.subTest(provider=provider):
                    await provider(pool=pool).close()
        pool.close.assert_not_called()
        driver.create_pool.assert_not_called()

    async def test_only_the_turn_inbox_closes_its_connection(self) -> None:
        client, inbox = MagicMock(), AsyncMock()
        client.aclose = AsyncMock()
        redis = MagicMock()
        redis.asyncio.from_url.return_value = inbox
        redis.exceptions.TimeoutError = TimeoutError
        modules = {
            "redis": redis,
            "redis.asyncio": redis.asyncio,
            "redis.exceptions": redis.exceptions,
        }
        with patch.dict(sys.modules, modules):
            for backend in (RedisDeliveryBackend, RedisRealtimeBackend, RedisStatusBackend):
                with self.subTest(backend=backend):
                    await backend(client=client).close()
            redis.asyncio.from_url.assert_not_called()
            with self.assertRaisesRegex(ValueError, "url="):
                RedisTurnBackend(client=client)
            await RedisTurnBackend(url="redis://localhost", client=client).close()
        client.aclose.assert_not_called()
        redis.asyncio.from_url.assert_called_once()
        inbox.aclose.assert_awaited_once()

    @unittest.skipUnless(_DSN, "requires a disposable PostgreSQL database")
    async def test_pool_remains_usable(self) -> None:
        import asyncpg

        async with asyncpg.create_pool(_DSN, min_size=1, max_size=3) as pool:
            for provider in (PostgresStore, PostgresAdvisoryLockManager, PostgresKnowledgeSource):
                instance = provider(pool=pool)
                try:
                    await instance.init()
                finally:
                    await instance.close()
                self.assertEqual(await pool.fetchval("SELECT 1"), 1)

    @unittest.skipUnless(_URL, "requires a disposable Redis database")
    async def test_client_remains_usable(self) -> None:
        import redis.asyncio

        async with redis.asyncio.from_url(_URL) as client:
            for backend in (
                RedisDeliveryBackend,
                RedisRealtimeBackend,
                RedisStatusBackend,
                RedisTurnBackend,
            ):
                await backend(url=_URL, client=client).close()
                self.assertTrue(await client.ping())
