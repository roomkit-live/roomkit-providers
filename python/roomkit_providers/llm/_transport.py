"""Run trusted HTTP transports on the calling loop, one queue per native call."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncIterator, Callable
from contextlib import asynccontextmanager, suppress

import httpx2

from .. import _native, _process
from ._tokens import Source, answered


async def protect_api_key(request: httpx2.Request) -> None:
    """Keep the api-key credential on the original request origin."""
    # httpx2 strips Authorization on cross-origin redirects. The redirect
    # carries the original request extensions, including this per-call origin.
    origin = request.extensions.setdefault("roomkit_origin", request.url.origin)
    if request.url.origin != origin:
        request.headers.pop("api-key", None)
        request.headers.pop("x-goog-api-key", None)


def host_client(transport: httpx2.AsyncBaseTransport, config: object) -> httpx2.AsyncClient:
    """Pass every attempt and redirect through the application's own transport."""
    timeout = httpx2.Timeout(
        getattr(config, "timeout", 30.0),
        connect=getattr(config, "connect_timeout", 5.0),
    )
    return httpx2.AsyncClient(
        transport=transport,
        trust_env=False,
        timeout=timeout,
        follow_redirects=True,
        event_hooks={"request": [protect_api_key]},
    )


async def _exchange(
    client: httpx2.AsyncClient,
    ask: _native._HttpRequest,
    on_error: Callable[[Exception], None] | None,
) -> None:
    writer = None
    try:
        method, url, headers, body = ask.parts()
        async with client.stream(method, url, headers=headers, content=body) as response:
            writer = ask.respond(response.status_code, response.headers.raw)
            async for chunk in response.aiter_bytes():
                if not await writer.write(chunk):
                    return
    except asyncio.CancelledError:
        if writer is None:
            ask.fail(True)
        raise
    except Exception as error:
        if on_error is not None:
            on_error(error)
        # A policy refusal is final. Never copy a host exception into native
        # failures: it may contain the URL, authorization or a request body.
        timed_out = isinstance(error, httpx2.TimeoutException)
        if writer is None:
            refused = not isinstance(error, httpx2.TransportError) or isinstance(
                error.__cause__, ValueError
            )
            unsent = isinstance(
                error, (httpx2.ConnectError, httpx2.ConnectTimeout, httpx2.PoolTimeout)
            )
            ask.fail(refused, unsent, timed_out)
        else:
            await writer.write(None, timed_out)
    finally:
        # Dropping the last sender is EOF, including for an empty HTTP body.
        del writer


async def _serve(
    client: httpx2.AsyncClient,
    asks: _native._TokenAsks,
    parallel: bool,
    on_error: Callable[[Exception], None] | None,
) -> None:
    # A chat retry supersedes the preceding exchange. A single image batch
    # can instead contain concurrent, independently billed exchanges.
    async with asyncio.TaskGroup() as group:
        current = None
        while (ask := await asks.next_http()) is not None:
            if current is not None and not parallel:
                current.cancel()
                with suppress(asyncio.CancelledError):
                    await current
            current = group.create_task(_exchange(client, ask, on_error))


@asynccontextmanager
async def serving(
    source: Source | None,
    label: str,
    client: httpx2.AsyncClient | None,
    *,
    parallel: bool = False,
    on_error: Callable[[Exception], None] | None = None,
) -> AsyncIterator[_native._TokenAsks | None]:
    with answered(source, label) as tokens:
        if client is None:
            yield tokens
            return
        asks = tokens if tokens is not None else _native._TokenAsks(label)
        worker = asyncio.create_task(_serve(client, asks, parallel, on_error))
        try:
            yield asks
        finally:
            if not _process.forked():
                asks.close()
                worker.cancel()
                with suppress(asyncio.CancelledError):
                    await worker
