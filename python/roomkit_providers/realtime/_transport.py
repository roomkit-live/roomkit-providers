"""HTTP control requests and synchronous binary streams for realtime sessions."""

from __future__ import annotations

import asyncio
import contextlib
from typing import Any
from urllib.parse import urlparse, urlunparse

import httpx2

from ._url_refusal import masking_url_refusal


class BinaryStream:
    """Keep a binary socket open across worker calls until the session closes it."""

    def __init__(self, url: str, max_size: int) -> None:
        from websockets.sync.client import connect

        self._stack = contextlib.ExitStack()
        self.socket = self._stack.enter_context(connect(url, close_timeout=2, max_size=max_size))

    def close(self) -> None:
        self._stack.close()


class RealtimeTransport:
    """Use short-lived async requests and one HTTP client for the worker thread."""

    def __init__(self, base_url: str, timeout: float, connect_timeout: float) -> None:
        self._base = urlparse(base_url)
        self._timeout = httpx2.Timeout(timeout, connect=connect_timeout)
        self.client: httpx2.Client | None = None

    def _endpoint(self, path: str, *, websocket: bool = False) -> str:
        """Keep the reverse proxy prefix and query for both transports."""
        scheme = self._base.scheme
        if websocket:
            scheme = {"http": "ws", "https": "wss"}.get(scheme, scheme)
        path = self._base.path.rstrip("/") + path
        return urlunparse(self._base._replace(scheme=scheme, path=path))

    def stream(self, path: str, max_size: int) -> BinaryStream:
        url = self._endpoint(path, websocket=True)
        return masking_url_refusal(lambda: BinaryStream(url, max_size))

    async def post_async(self, path: str, **kwargs: Any) -> httpx2.Response:
        async with httpx2.AsyncClient(timeout=self._timeout) as client:
            return await client.post(self._endpoint(path), **kwargs)

    def open(self) -> None:
        # A repeated start may race with a worker using the current client.
        if self.client is None:
            self.client = masking_url_refusal(lambda: httpx2.Client(timeout=self._timeout))

    def request(self, method: str, path: str, **kwargs: Any) -> httpx2.Response:
        client = self.client
        if client is None:
            raise ConnectionError("the realtime session is closed")
        return client.request(method, self._endpoint(path), **kwargs)

    async def close(self) -> None:
        client, self.client = self.client, None
        if client is not None:
            await asyncio.to_thread(client.close)
