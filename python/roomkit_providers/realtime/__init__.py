"""Redis ephemeral events and speech-to-speech providers."""

from __future__ import annotations

import asyncio
import json
from typing import Any

from roomkit.realtime import EphemeralCallback, EphemeralEvent, RealtimeBackend

from roomkit_providers import _native
from roomkit_providers._redis import Listener, owned_client, result

__all__ = ["RedisRealtimeBackend"]


def _event(data: str) -> EphemeralEvent:
    return EphemeralEvent.from_dict(json.loads(data))


class RedisRealtimeBackend(RealtimeBackend):
    """Redis pub/sub with an independent bounded queue for every callback."""

    def __init__(
        self,
        url: str = "redis://localhost:6379",
        *,
        client: Any = None,
        channel_prefix: str = "roomkit:realtime",
        max_queue_size: int = 100,
    ) -> None:
        owned_client(client, "roomkit.realtime.RedisRealtimeBackend")
        self._native = _native._RedisRealtime(url, channel_prefix, max_queue_size)
        self._subscribers: dict[str, Listener[EphemeralEvent]] = {}
        self._lock = asyncio.Lock()
        self._closed = False

    async def publish(self, channel: str, event: EphemeralEvent) -> None:
        if not self._closed:
            await result(self._native.publish(channel, json.dumps(event.to_dict())))

    async def subscribe(self, channel: str, callback: EphemeralCallback) -> str:
        async with self._lock:
            if self._closed:
                raise RuntimeError("RedisRealtimeBackend is closed")
            token, source = await result(self._native.subscribe(channel))
            self._subscribers[token] = Listener(source, callback, _event)
            return token

    async def unsubscribe(self, subscription_id: str) -> bool:
        async with self._lock:
            sub = self._subscribers.pop(subscription_id, None)
        if sub is None:
            return False
        await sub.stop()
        return True

    async def close(self) -> None:
        async with self._lock:
            if self._closed:
                return
            self._closed = True
            pending, self._subscribers = self._subscribers, {}
        await result(self._native.close())
        for sub in pending.values():
            await sub.stop()

    @property
    def subscription_count(self) -> int:
        """Number of active local subscriptions."""
        return len(self._subscribers)
