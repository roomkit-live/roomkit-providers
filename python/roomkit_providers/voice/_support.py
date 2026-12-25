"""Task lifetimes, callbacks and content logging shared by transport adapters."""

from __future__ import annotations

import asyncio
import logging
from collections.abc import Callable, Coroutine
from typing import Any

from roomkit import content_logging_enabled
from roomkit.voice import VoiceSession

logger = logging.getLogger(__name__)

TransportDisconnectCallback = Callable[[VoiceSession], Any]
AudioPlayedCallback = Callable[[VoiceSession, Any], Any]


async def cancel_and_wait(
    *tasks: asyncio.Task[Any] | None, log_errors_to: logging.Logger | None = None
) -> None:
    """Drain workers before propagating caller cancellation, skipping self-disconnect."""
    caller = asyncio.current_task()
    pending = {task for task in tasks if task is not None and task is not caller}
    if not pending:
        return
    for task in pending:
        task.cancel()
    cancelled = False
    while any(not task.done() for task in pending):
        try:
            await asyncio.wait(pending)
        except asyncio.CancelledError:
            cancelled = True
    for task in pending:
        if task.cancelled():
            continue
        error = task.exception()
        if error and log_errors_to:
            log_errors_to.error("Worker %s failed", task.get_name(), exc_info=error)
    if cancelled:
        raise asyncio.CancelledError


async def _finish_cleanup(coro: Coroutine[Any, Any, object]) -> None:
    """Finish releasing resources before propagating a caller's cancellation."""
    task = asyncio.create_task(coro, name="resource_cleanup")
    cancelled = False
    while not task.done():
        try:
            await asyncio.shield(task)
        except asyncio.CancelledError:
            cancelled = True
    task.result()
    if cancelled:
        raise asyncio.CancelledError


def log_task_exception(task: asyncio.Task[Any]) -> None:
    """Done-callback that logs unhandled exceptions from fire-and-forget tasks.

    Attach to any :func:`asyncio.create_task` result to prevent silent
    exception loss::

        task = loop.create_task(some_coro())
        task.add_done_callback(log_task_exception)

    Cancelled tasks are silently ignored.
    """
    if task.cancelled():
        return
    exc = task.exception()
    if exc is not None:
        logger.error(
            "Unhandled exception in task %s: %s",
            task.get_name(),
            exc,
            exc_info=exc,
        )


def subscribe_callback[T](callbacks: list[T], callback: T) -> Callable[[], None]:
    """Append a callback and return a function removing this registration once."""
    callbacks.append(callback)
    removed = False

    def unsubscribe() -> None:
        nonlocal removed
        if not removed:
            removed = True
            if callback in callbacks:
                callbacks.remove(callback)

    return unsubscribe


def redact(value: object) -> str:
    """Return *value* for logging, redacted unless content logging is enabled.

    When disabled (the default) returns a length-only placeholder that leaks no
    content; when enabled returns ``str(value)`` verbatim.
    """
    if value is None:
        return "<none>"
    text = value if isinstance(value, str) else str(value)
    if content_logging_enabled():
        return text
    return f"<redacted:{len(text)} chars>"


def log_content(
    logger: logging.Logger, level: int, message: str, *args: object, content: object
) -> None:
    """Log *message* at *level* with the length of *content*, never
    *content* itself, which goes to DEBUG through :func:`redact`: what a
    person said or an agent wrote reaches no record above DEBUG, and one at
    DEBUG only with content logging enabled. The records name
    the caller's line."""
    if content is None:
        size = "<none>"
    else:
        size = f"{len(content if isinstance(content, str) else str(content))} chars"
    logger.log(level, f"{message} ({size})", *args, stacklevel=2)
    if logger.isEnabledFor(logging.DEBUG):
        logger.debug(f"{message}: %s", *args, redact(content), stacklevel=2)


async def _play_to_end(task: asyncio.Task[None]) -> bool:
    """Only a playback interrupt may turn cancellation into a normal return."""
    caller = asyncio.current_task()
    requested = caller.cancelling() if caller else 0
    try:
        await task
    except asyncio.CancelledError:
        if caller and caller.cancelling() > requested:
            raise
        return False
    # A producer can swallow cancellation while unwinding its stream.
    if caller and caller.cancelling() > requested:
        raise asyncio.CancelledError
    return True
