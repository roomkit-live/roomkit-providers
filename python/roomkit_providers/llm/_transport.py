"""Run trusted HTTP transports on the calling loop, one queue per native call."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager, suppress

import httpx2

from .. import _native, _process
from ._tokens import Source, answered


async def protect_api_key(request: httpx2.Request) -> None:
    """Apply the origin boundary to Azure's nonstandard credential header."""
    # httpx2 strips Authorization on cross-origin redirects. The redirect
    # carries the original request extensions, including this per-call origin.
    origin = request.extensions.setdefault("roomkit_origin", request.url.origin)
    if request.url.origin != origin:
        request.headers.pop("api-key", None)


async def _exchange(client: httpx2.AsyncClient, ask: _native._HttpRequest) -> None:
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
        # A policy refusal is final. Never copy a host exception into native
        # failures: it may contain the URL, authorization or a request body.
        if writer is None:
            refused = not isinstance(error, httpx2.TransportError) or isinstance(
                error.__cause__, ValueError
            )
            ask.fail(refused)
        else:
            await writer.write(None)
    finally:
        # Dropping the last sender is EOF, including for an empty HTTP body.
        del writer


async def _serve(client: httpx2.AsyncClient, asks: _native._TokenAsks) -> None:
    current = None
    try:
        while (ask := await asks.next_http()) is not None:
            # A retry can arrive while its predecessor is still sending a body.
            if current:
                current.cancel()
                with suppress(asyncio.CancelledError):
                    await current
            current = asyncio.create_task(_exchange(client, ask))
    finally:
        if current:
            current.cancel()
            with suppress(asyncio.CancelledError):
                await current


@asynccontextmanager
async def serving(
    source: Source | None, label: str, client: httpx2.AsyncClient | None
) -> AsyncIterator[_native._TokenAsks | None]:
    with answered(source, label) as tokens:
        if client is None:
            yield tokens
            return
        asks = tokens if tokens is not None else _native._TokenAsks(label)
        worker = asyncio.create_task(_serve(client, asks))
        try:
            yield asks
        finally:
            if not _process.forked():
                asks.close()
                worker.cancel()
                with suppress(asyncio.CancelledError):
                    await worker
