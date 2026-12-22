"""Persistent delivery through Redis Streams."""

from __future__ import annotations

import asyncio
import math
from typing import TYPE_CHECKING, Any
from uuid import uuid4

from roomkit.delivery import DeliveryBackend, DeliveryItem, DeliveryItemStatus, run_worker_loop

from roomkit_providers import _native
from roomkit_providers._redis import owned_client, result

if TYPE_CHECKING:
    from roomkit import RoomKit

__all__ = ["RedisDeliveryBackend"]


class RedisDeliveryBackend(DeliveryBackend):
    """At-least-once delivery on Redis 6.2+. Use one group for cooperating workers."""

    def __init__(
        self,
        url: str = "redis://localhost:6379",
        *,
        client: Any = None,
        stream_prefix: str = "roomkit:delivery",
        group_name: str = "roomkit-workers",
        max_dead_letter_size: int = 10_000,
        claim_idle_seconds: float = 60.0,
        retry_delay: float = 1.0,
        max_retry_delay: float = 60.0,
    ) -> None:
        owned_client(client, "roomkit.delivery.RedisDeliveryBackend")
        if not math.isfinite(claim_idle_seconds) or claim_idle_seconds <= 0:
            raise ValueError("claim_idle_seconds must be finite and positive")
        if not (0 <= retry_delay <= max_retry_delay and math.isfinite(max_retry_delay)):
            raise ValueError(
                "retry delays must be finite, with 0 <= retry_delay <= max_retry_delay"
            )
        self._native = _native._RedisDelivery(
            url,
            stream_prefix,
            group_name,
            max_dead_letter_size,
            claim_idle_seconds,
            retry_delay,
            max_retry_delay,
        )
        self._id = uuid4().hex[:12]
        self._items: dict[str, DeliveryItem] = {}
        self._lock = asyncio.Lock()

    async def enqueue(self, item: DeliveryItem) -> None:
        item.status = DeliveryItemStatus.PENDING
        await result(self._native.enqueue(item.model_dump_json()))

    async def dequeue(
        self,
        worker_id: str,
        batch_size: int = 1,
        timeout: float = 5.0,  # noqa: ASYNC109 - SDK protocol
    ) -> list[DeliveryItem]:
        rows = await result(self._native.dequeue(worker_id, batch_size, max(timeout, 0.0)))
        items = [DeliveryItem.model_validate_json(row) for row in rows]
        # The SDK worker records its outcome on this same object before settling.
        self._items.update((item.id, item) for item in items)
        return items

    async def _settle(
        self, item_id: str, *, retry: bool = False, bury: bool = False, error: str | None = None
    ) -> None:
        item = self._items.get(item_id)
        if item is None:
            return
        data = item.model_dump_json() if retry or bury else None
        await result(self._native.settle(item_id, data, bury, error))
        if self._items.get(item_id) is item:
            del self._items[item_id]

    async def ack(self, item_id: str) -> None:
        await self._settle(item_id)

    async def nack(self, item_id: str, error: str | None = None) -> None:
        await self._settle(item_id, retry=True, error=error)

    async def dead_letter(self, item_id: str, error: str) -> None:
        await self._settle(item_id, bury=True, error=error)

    async def get_queue_depth(self) -> int:
        return await result(self._native.depth())

    async def get_dead_letter_items(self, limit: int = 50) -> list[DeliveryItem]:
        if limit < 0:
            raise ValueError(f"limit must not be negative, got {limit}")
        return [
            DeliveryItem.model_validate_json(row)
            for row in await result(self._native.dead_letters(limit))
        ]

    async def start(self, kit: RoomKit) -> None:
        async with self._lock:
            if self._worker_task is None:
                await result(self._native.prepare())
                self._worker_task = asyncio.create_task(
                    run_worker_loop(self, kit, self._id, batch_size=5, poll_timeout=2.0),
                    name="redis-delivery-worker",
                )

    async def close(self) -> None:
        async with self._lock:
            await self._cancel_worker_task()
            await result(self._native.close())
            self._items.clear()
