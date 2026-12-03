"""What a native call gives, awaited on a future the native module does not
hold.

The native module holds the future its call settles until the call ends.
A call that waits for what may never come, the next event of a stream or a
gateway's connection, holds through that future the task awaiting it, and
with the task what it holds: a start abandoned with its closed event loop,
and its source, would outlive the host and keep the connection open. Awaited
here, the call's future holds the task only weakly, and the source is
collected with the task.
"""

from __future__ import annotations

import asyncio
import weakref
from collections.abc import Awaitable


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
