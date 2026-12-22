"""Redis contracts. Live tests only run on a local server with a fresh key prefix."""

from __future__ import annotations

import asyncio
import os
import unittest
from urllib.parse import urlsplit
from uuid import uuid4

from roomkit.delivery import DeliveryItem, DeliveryItemStatus
from roomkit.orchestration import StatusEntry
from roomkit.realtime import EphemeralEvent, EphemeralEventType
from roomkit.testing import check_turn_broker, check_turn_registry
from roomkit_providers.delivery import RedisDeliveryBackend
from roomkit_providers.orchestration import RedisStatusBackend
from roomkit_providers.realtime import RedisRealtimeBackend
from roomkit_providers.turns import RedisTurnBackend

_URL = os.environ.get("ROOMKIT_TEST_REDIS_URL")


class Construction(unittest.IsolatedAsyncioTestCase):
    def test_shared_clients_are_never_silently_ignored(self) -> None:
        with self.assertRaisesRegex(ValueError, "roomkit.RedisTurnBackend"):
            RedisTurnBackend(client=object())
        with self.assertRaisesRegex(TypeError, "roomkit.RedisTurnBackend"):
            RedisTurnBackend("redis://localhost", client=object())

        for provider, module in (
            (RedisDeliveryBackend, "delivery"),
            (RedisRealtimeBackend, "realtime"),
            (RedisStatusBackend, "orchestration"),
        ):
            with (
                self.subTest(provider=provider),
                self.assertRaisesRegex(TypeError, f"roomkit.{module}.{provider.__name__}"),
            ):
                provider(client=object())

    def test_invalid_claim_and_retry_settings(self) -> None:
        for seconds in (0, -1, float("nan"), float("inf")):
            with self.assertRaisesRegex(ValueError, "claim_idle_seconds"):
                RedisDeliveryBackend(claim_idle_seconds=seconds)
        with self.assertRaisesRegex(ValueError, "retry"):
            RedisDeliveryBackend(retry_delay=2, max_retry_delay=1)

    def test_url_error_does_not_include_input(self) -> None:
        for provider in (
            RedisTurnBackend,
            RedisDeliveryBackend,
            RedisRealtimeBackend,
            RedisStatusBackend,
        ):
            with self.subTest(provider=provider), self.assertRaises(ValueError) as exc:
                provider("invalid-private-url")
            self.assertNotIn("private", str(exc.exception))

    async def test_closing_before_first_use_is_local_and_idempotent(self) -> None:
        for backend in (
            RedisTurnBackend(),
            RedisDeliveryBackend(),
            RedisRealtimeBackend(),
            RedisStatusBackend(),
        ):
            await backend.close()
            await backend.close()
        with self.assertRaisesRegex(RuntimeError, "closed"):
            await backend.subscribe(lambda _: None)


@unittest.skipUnless(_URL, "set ROOMKIT_TEST_REDIS_URL to a local test server")
class Live(unittest.IsolatedAsyncioTestCase):
    def setUp(self) -> None:
        assert _URL
        self.assertIn(urlsplit(_URL).hostname, ("localhost", "127.0.0.1", "::1"))
        self.url = _URL
        self.prefix = f"test:{uuid4().hex}"

    async def test_native_turn_ports_meet_the_sdk_contract(self) -> None:
        backend = RedisTurnBackend(self.url, key_prefix=self.prefix)
        self.addAsyncCleanup(backend.close)
        await check_turn_broker(backend._ports)
        await check_turn_registry(backend._ports)

    async def test_distinct_nodes_share_presence_only_within_their_namespace(self) -> None:
        def node(prefix: str) -> RedisTurnBackend:
            backend = RedisTurnBackend(self.url, key_prefix=prefix)
            self.addAsyncCleanup(backend.close)
            return backend

        first, second = node(self.prefix), node(self.prefix)
        self.assertTrue(await first.claim_presence("chat", "room", True))
        self.assertFalse(await second.claim_presence("chat", "room", True))
        other = node(self.prefix + ":other")
        self.assertTrue(await other.claim_presence("chat", "room", True))
        self.assertTrue(await second.claim_presence("chat", "room", False))

    def queue(self, idle: float = 60.0) -> RedisDeliveryBackend:
        queue = RedisDeliveryBackend(
            self.url, stream_prefix=self.prefix, retry_delay=0.1, claim_idle_seconds=idle
        )
        self.addAsyncCleanup(queue.close)
        return queue

    async def test_retry_persists_then_exhaustion_keeps_the_failed_request(self) -> None:
        source = self.queue()
        target = self.queue()
        item = DeliveryItem(
            room_id="room",
            content="request",
            max_retries=1,
            addressed_to=["agent"],
            idempotency_key="operation",
            session_id="session",
            silent=True,
            metadata={"k": [1, 2]},
        )
        await source.enqueue(item)
        (first,) = await target.dequeue("first", timeout=0)
        self.assertEqual(first.worker_id, "first")
        self.assertEqual(first.status, DeliveryItemStatus.IN_PROGRESS)
        await target.nack(item.id, "try again")
        self.assertEqual(await source.get_queue_depth(), 1)
        self.assertEqual(await source.dequeue("second", timeout=0), [])
        (second,) = await source.dequeue("second", timeout=2)
        self.assertEqual((second.id, second.retry_count, second.error), (item.id, 1, "try again"))
        await source.nack(item.id, "exhausted")
        await source.ack(item.id)
        self.assertEqual(await target.get_queue_depth(), 0)
        self.assertEqual(await target.get_dead_letter_items(0), [])
        with self.assertRaises(ValueError):
            await source.get_dead_letter_items(-1)
        (failed,) = await target.get_dead_letter_items()
        self.assertEqual(
            failed,
            item.model_copy(
                update=dict(status=DeliveryItemStatus.DEAD_LETTER, error="exhausted", retry_count=2)
            ),
        )

    async def test_lease_renewal_then_reclamation_after_close(self) -> None:
        first, second = self.queue(0.24), self.queue(0.24)
        item = DeliveryItem(room_id="room", content="request")
        await first.enqueue(item)
        await first.dequeue("one", timeout=0)
        await asyncio.sleep(0.48)
        self.assertEqual(await second.dequeue("two", timeout=0), [])
        await first.close()
        await asyncio.sleep(0.3)
        (new,) = await second.dequeue("two", timeout=0)
        self.assertEqual(new.id, item.id)
        await second.ack(new.id)
        self.assertEqual(await second.get_queue_depth(), 0)

    async def test_status_filter_order_cap_and_callback_removal(self) -> None:
        def status() -> RedisStatusBackend:
            backend = RedisStatusBackend(self.url, key_prefix=self.prefix, max_entries=3)
            self.addAsyncCleanup(backend.close)
            return backend

        sender, receiver = status(), status()
        seen = asyncio.Queue()
        await receiver.subscribe(seen.put_nowait)
        for index, agent in enumerate(("first", "two", "three", "two")):
            entry = StatusEntry(
                ts="now",
                agent_id=agent,
                action=str(index),
                status="info",
                metadata={"index": index},
            )
            await sender.publish(entry)
            self.assertEqual(await asyncio.wait_for(seen.get(), 2), entry)
        await receiver.unsubscribe(seen.put_nowait)
        self.assertEqual([e.action for e in await receiver.recent(0)], ["1", "2", "3"])
        self.assertEqual(
            [e.action for e in await receiver.recent(1, agent_id="three", status="info")], ["2"]
        )
        self.assertEqual(await receiver.recent(1, status="failed"), [])
        self.assertEqual(await receiver.recent(1, status="unknown"), [])
        await receiver.subscribe(seen.put)
        await sender.publish(entry)
        self.assertEqual(await asyncio.wait_for(seen.get(), 2), entry)
        self.assertTrue(seen.empty())

    async def test_realtime_round_trip_slow_subscriber_drops_oldest(self) -> None:
        sender = RedisRealtimeBackend(self.url, channel_prefix=self.prefix)
        receiver = RedisRealtimeBackend(self.url, channel_prefix=self.prefix, max_queue_size=1)
        self.addAsyncCleanup(sender.close)
        self.addAsyncCleanup(receiver.close)
        release = asyncio.Event()
        fast, slow = asyncio.Queue(), asyncio.Queue()

        async def blocked(event: EphemeralEvent) -> None:
            await slow.put(event)
            await release.wait()

        first = await receiver.subscribe_to_room("room", blocked)
        second = await receiver.subscribe_to_room("room", fast.put)
        other = await receiver.subscribe("other", fast.put)
        self.assertEqual(receiver.subscription_count, 3)
        for index in range(3):
            event = EphemeralEvent("room", EphemeralEventType.CUSTOM, "user", data={"index": index})
            await sender.publish_to_room("room", event)
            self.assertEqual(await asyncio.wait_for(fast.get(), 2), event)
            if index == 0:
                self.assertEqual(await asyncio.wait_for(slow.get(), 2), event)
        release.set()
        self.assertEqual(await asyncio.wait_for(slow.get(), 2), event)
        self.assertTrue(await receiver.unsubscribe(first))
        self.assertFalse(await receiver.unsubscribe(first))
        self.assertTrue(await receiver.unsubscribe(other))
        await sender.publish_to_room("room", event)
        self.assertEqual(await asyncio.wait_for(fast.get(), 2), event)
        self.assertTrue(await receiver.unsubscribe(second))
        self.assertEqual(receiver.subscription_count, 0)

    async def test_migration_with_a_shared_sdk_client(self) -> None:
        try:
            from redis.asyncio import Redis
        except ImportError:
            self.skipTest("install the SDK Redis extra for the shared-client test")
        from roomkit.delivery import RedisDeliveryBackend as SharedDelivery
        from roomkit.models.delivery import DeliveryOutcome

        client = Redis.from_url(self.url)
        self.addAsyncCleanup(client.aclose)
        legacy = SharedDelivery(client=client, stream_prefix=self.prefix, retry_delay=0)
        self.addAsyncCleanup(legacy.close)
        native = self.queue()
        await native.dequeue("initialize", timeout=0)
        for sender, worker in ((native, legacy), (legacy, native)):
            request = DeliveryItem(room_id="room", content="check migration")
            await sender.enqueue(request)
            (item,) = await worker.dequeue("first", timeout=1)
            item.outcome = DeliveryOutcome(status="failed", reason="test")
            await worker.nack(item.id, "retry")
            (retry,) = await sender.dequeue("second", timeout=1)
            self.assertEqual((retry.id, retry.retry_count), (request.id, 1))
            self.assertEqual(retry.outcome, item.outcome)
            await sender.dead_letter(retry.id, "refused")
            (failed,) = await worker.get_dead_letter_items(limit=1)
            self.assertEqual(failed.id, item.id)
            self.assertEqual(failed.outcome, item.outcome)
        await legacy.close()
        await native.close()
        self.assertTrue(await client.ping())

    async def test_old_worker_cannot_settle_a_reclaimed_entry(self) -> None:
        # A short reclamation interval lets the second worker take the
        # entry before the first worker would normally renew its lease.
        first, second = self.queue(60), self.queue(0.1)
        request = DeliveryItem(room_id="room", content="do not duplicate")
        await first.enqueue(request)
        (old,) = await first.dequeue("old", timeout=0)
        await asyncio.sleep(0.2)
        (new,) = await second.dequeue("new", timeout=0)
        self.assertEqual(old.id, new.id)
        await first.dead_letter(old.id, "too late")
        self.assertEqual(await first.get_dead_letter_items(), [])
        self.assertEqual(await first.get_queue_depth(), 1)
        await second.ack(new.id)
        self.assertEqual(await first.get_queue_depth(), 0)

    async def test_status_callback_can_unsubscribe_itself(self) -> None:
        status = RedisStatusBackend(self.url, key_prefix=self.prefix)
        self.addAsyncCleanup(status.close)
        seen = []
        updates = asyncio.Queue()

        async def once(entry: StatusEntry) -> None:
            seen.append(entry)
            await status.unsubscribe(once)

        await status.subscribe(once)
        await status.subscribe(updates.put)
        for action in ("first", "second"):
            entry = StatusEntry(ts="now", agent_id="agent", action=action, status="ok")
            await status.publish(entry)
            self.assertEqual(await asyncio.wait_for(updates.get(), 2), entry)
        self.assertEqual([entry.action for entry in seen], ["first"])
