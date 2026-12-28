"""Run capture callbacks on the application's event loop."""

from __future__ import annotations

import asyncio
from collections.abc import Callable, Coroutine
from typing import Any

import roomkit.video


class _LegacyNotifications:
    """SDKs predating coordinated video shutdown dispatch notifications independently.

    A callback can join a concurrent kit.close(). Only the SDK knows which
    listeners are waiting for that close, so those releases cannot drain here.
    """

    def __init__(self) -> None:
        self._tasks: set[asyncio.Task[None]] = set()

    def start(self, notify: Callable[[], Coroutine[Any, Any, None]]) -> None:
        task = asyncio.create_task(notify())
        self._tasks.add(task)
        task.add_done_callback(self._tasks.discard)

    async def drain(self) -> None:
        """Legacy SDKs do not wait for outstanding device callbacks."""


Notifications = getattr(roomkit.video, "VideoCallbackTasks", _LegacyNotifications)
