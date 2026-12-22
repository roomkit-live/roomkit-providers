"""Connection ownership and failures shared by the native Redis backends."""

import asyncio
import inspect
import logging
from collections.abc import Awaitable, Callable
from typing import Any

from roomkit_providers import _native


def owned_client(client: Any, original: str) -> None:
    if client is not None:
        raise TypeError(
            f"The native Redis backend owns its connections. Pass url= or use {original} "
            "to share a redis.asyncio client."
        )


async def result[T](pending: Awaitable[tuple[str, T]]) -> T:
    code, value = await pending
    if code == "timeout":
        raise TimeoutError("Redis operation timed out")
    if code:
        raise ConnectionError("Redis operation failed")
    return value


class Listener[T]:
    """Keep Python callbacks on the subscribing loop and acknowledge after each call."""

    def __init__(
        self,
        source: _native._RedisSubscription,
        callback: Callable[[T], Any],
        decode: Callable[[str], T],
    ) -> None:
        self.source = source
        self.callback = callback
        self._closed = False
        self._task = asyncio.create_task(self._run(decode), name="redis-subscriber")

    async def _run(self, decode: Callable[[str], T]) -> None:
        while not self._closed:
            data = await result(self.source.read())
            if data is None:
                return
            try:
                pending = self.callback(decode(data))
                if inspect.isawaitable(pending):
                    await pending
            except Exception:
                logging.getLogger(__name__).warning("Redis subscriber callback failed")

    async def stop(self) -> None:
        self._closed = True
        try:
            await result(self.source.stop())
        finally:
            if self._task is not asyncio.current_task():
                self._task.cancel()
                await asyncio.gather(self._task, return_exceptions=True)
