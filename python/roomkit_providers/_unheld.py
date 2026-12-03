"""What a native call gives, awaited on a future the native module does not
hold.

The native module holds the future its call settles until the call ends.
A call that waits for what may never come, the next event of a stream or a
gateway's connection, holds through that future the task awaiting it, and
with the task what it holds: a start abandoned with its closed event loop,
and its source, would outlive the host and keep the connection open. Awaited
here, the call's future holds the task only weakly, and the source is
collected with the task. A task that awaits a call here is held by its
source while it runs (``held``): asyncio holds a task only weakly, and a
host may keep the source without the task it started it in.
"""

from __future__ import annotations

import asyncio
import weakref
from collections.abc import Awaitable, Iterator
from contextlib import contextmanager
from typing import Any


async def unheld[T](asked: Awaitable[T]) -> T:
    """What `asked`, a native call's awaitable, gives, awaited on a future
    of its own, which the native module does not hold. Cancelling the wait
    cancels `asked`."""
    call = asyncio.ensure_future(asked)
    waited: asyncio.Future[T] = asyncio.get_running_loop().create_future()
    waiting = weakref.ref(waited)

    def settled(call: asyncio.Future[T]) -> None:
        waited = waiting()
        if waited is None or waited.done():
            return
        if call.cancelled():
            waited.cancel()
        elif (error := call.exception()) is not None:
            waited.set_exception(error)
        else:
            waited.set_result(call.result())

    def cancelled(waited: asyncio.Future[T]) -> None:
        if waited.cancelled():
            call.cancel()

    call.add_done_callback(settled)
    waited.add_done_callback(cancelled)
    return await waited


@contextmanager
def held(tasks: set[asyncio.Task[Any]]) -> Iterator[None]:
    """The running task held in `tasks`, its source's, until the block ends:
    it runs as long as its source is held, and goes with it."""
    task = asyncio.current_task()
    if task is None:
        yield
        return
    tasks.add(task)
    try:
        yield
    finally:
        tasks.discard(task)
