"""RoomKit types around the native Chert APIs. All networking runs in Rust."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncGenerator

from pydantic import TypeAdapter
from roomkit.models.delivery import InboundMessage, ProviderResult
from roomkit.models.event import RoomEvent
from roomkit.providers.imessage import (
    ChertConfig,
    ChertIMessageProvider,
    ChertSharedConfig,
    ChertSharedIMessageProvider,
)

from .. import _native, _process
from ..llm._failure import failing_as_roomkit

_INBOX = TypeAdapter(list[InboundMessage])


class _Delivery:
    _sender: _native._ChertIMessage | None

    def _open(self) -> _native._ChertIMessage:
        _process.enter()
        if self._sender is None:
            raise RuntimeError("Chert provider is closed")
        return self._sender

    async def send(self, event: RoomEvent, to: str) -> ProviderResult:
        with failing_as_roomkit():
            reply = await self._open().send(event.model_dump_json(), to)
        return ProviderResult.model_validate_json(reply)

    async def close(self) -> None:
        _process.enter()
        self._sender = None


class Dedicated(_Delivery, ChertIMessageProvider):
    """Reuse RoomKit's public contract without constructing its HTTP client."""

    def __init__(self, config: ChertConfig) -> None:
        _process.start()
        self._reads: set[asyncio.Future[str]] = set()
        self._sender = _native._ChertIMessage.dedicated(
            config.tenant,
            config.signing_secret.get_secret_value(),
            config.webhook_secret.get_secret_value() if config.webhook_secret else None,
            config.timeout,
            config.connect_timeout,
        )

    @property
    def name(self) -> str:
        return "ChertIMessageProvider"

    def verify_signature(self, payload: bytes, signature: str) -> bool:
        return self._open().verify_signature(payload, signature)

    def webhook(self, payload: bytes, signature: str, *, channel_id: str) -> InboundMessage | None:
        message = self._open().webhook(payload, signature, channel_id)
        return None if message is None else InboundMessage.model_validate_json(message)

    async def send_to_handle(
        self, event: RoomEvent, handle: str, *, phone_line_id: str | None = None
    ) -> ProviderResult:
        with failing_as_roomkit():
            reply = await self._open().send_to_handle(
                event.model_dump_json(), handle, phone_line_id
            )
        return ProviderResult.model_validate_json(reply)

    async def message_status(self, message_id: str) -> ProviderResult:
        with failing_as_roomkit():
            reply = await self._open().message_status(message_id)
        return ProviderResult.model_validate_json(reply)

    async def events(
        self, *, channel_id: str, since: str | None = None
    ) -> AsyncGenerator[InboundMessage]:
        stream = self._open().events(channel_id, since)
        while self._sender is not None:
            _process.enter()
            with failing_as_roomkit():
                read = asyncio.ensure_future(stream.next())
                self._reads.add(read)
                try:
                    raw = await read
                except asyncio.CancelledError:
                    task = asyncio.current_task()
                    if self._sender is None and (task is None or not task.cancelling()):
                        return
                    raise
                finally:
                    self._reads.discard(read)
            yield InboundMessage.model_validate_json(raw)

    async def close(self) -> None:
        await super().close()
        for read in self._reads:
            read.cancel()


class Shared(_Delivery, ChertSharedIMessageProvider):
    """Shared contacts are validated in both RoomKit and the Rust client."""

    def __init__(self, config: ChertSharedConfig) -> None:
        _process.start()
        self._sender = _native._ChertIMessage.shared(
            str(config.project_id),
            str(config.line_id),
            config.api_key.get_secret_value(),
            {alias: phone.get_secret_value() for alias, phone in config.contacts.items()},
            config.timeout,
            config.connect_timeout,
        )

    @property
    def name(self) -> str:
        return "ChertSharedIMessageProvider"

    async def inbox(self, *, channel_id: str) -> list[InboundMessage]:
        with failing_as_roomkit():
            messages = await self._open().inbox(channel_id)
        return _INBOX.validate_json(messages)
