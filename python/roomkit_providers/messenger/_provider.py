"""A RoomKit Messenger provider over any Messenger provider of the contract
(RFC Appendix A.5), and the reader of a vendor's webhook.

What RoomKit asks of a Messenger provider is translated here, once, for
every Messenger provider the native module holds: the event crosses as JSON
with the recipient; the result comes back as RoomKit's ``ProviderResult``,
a refusal among them; an error the provider raised in place of a result as
RoomKit's ``ProviderError``. How long the provider's request took, when it
measured one, is written on the telemetry RoomKit's channel hands the
provider (``roomkit.delivery.send_ms``), as RoomKit's own providers write
it. A signature check raises what RoomKit's provider of the vendor raises.

A vendor's Python provider takes its configuration alone; its webhook
reader is a module function made here (``webhook_reader``), which gives the
list of messages a webhook brings.
"""

from __future__ import annotations

import json
from collections.abc import Callable
from contextlib import suppress
from copy import deepcopy
from typing import Any, ClassVar, Self

from pydantic import BaseModel
from roomkit.models import InboundMessage, ProviderResult, RoomEvent
from roomkit.providers.messenger import MessengerProvider as RoomKitMessengerProvider
from roomkit.telemetry import NoopTelemetryProvider

from .. import _native, _process
from ..llm._failure import failing_as_roomkit
from ._config import Config, Veiled


class Provider[C: BaseModel](RoomKitMessengerProvider):
    """A RoomKit Messenger provider over a Messenger provider the native
    module holds.

    Its name comes from the native provider, read once, when it is built. A
    vendor's class is one statement, which names its configuration::

        class Vendor(Provider[VendorConfig | RoomKitVendorConfig], config=VendorConfig):
            ...
    """

    _configured_by: ClassVar[type[Config]]
    """The provider's configuration, which names its vendor."""

    def __init_subclass__(cls, *, config: type[Config] | None = None, **kwargs: Any) -> None:
        super().__init_subclass__(**kwargs)
        if config is None:
            if not hasattr(cls, "_configured_by"):
                raise TypeError("a Messenger provider's class names its configuration (config=...)")
            return
        cls._configured_by = config

    def __init__(self, config: C) -> None:
        """Build the provider of ``config``, the provider's own configuration
        or RoomKit's of the same provider. The configuration is read once,
        here."""
        # From here on no frame holds the configuration as it shows itself.
        veiled = Veiled(config, type(self)._configured_by)
        if not veiled.taken():
            raise TypeError(
                "config must be the provider's own configuration, or RoomKit's of the same "
                "provider: one derived from either belongs to another provider"
            )
        _process.enter()
        with failing_as_roomkit():
            native = veiled.native_messenger()
        self._config = veiled.held()
        self._hold(native)

    @classmethod
    def _over(cls, native: _native._MessengerProvider) -> Self:
        """A provider over a native provider already built: for the tests of
        the crossing, which script one."""
        provider = cls.__new__(cls)
        provider._hold(native)
        return provider

    def _hold(self, native: _native._MessengerProvider) -> None:
        """Hold `native`, and the name it gives itself."""
        self._native = native
        self._name = native.name

    @property
    def name(self) -> str:
        """The name RoomKit records the provider under: its own class's in
        RoomKit, which it takes the place of."""
        return self._name

    async def send(self, event: RoomEvent, to: str) -> ProviderResult:
        """Send ``event`` to the Messenger user ``to``: what the vendor makes
        of that is its own, as RoomKit's provider of the vendor makes it."""
        _process.start()
        with failing_as_roomkit():
            given, send_ms = await self._native.send(event.model_dump_json(), to)
            # A provider may measure its request and fail after it: the
            # measure is written first, as RoomKit's own providers write it.
            for measured in send_ms:
                self._measured(measured)
            if isinstance(given, BaseException):
                raise given
        return ProviderResult.model_validate_json(given)

    def verify_signature(self, payload: bytes, signature: str) -> bool:
        """Whether ``signature`` signs ``payload``, as the vendor checks it;
        what it raises is what RoomKit's provider of the vendor raises."""
        _process.start()
        return self._native.verify_signature(payload, signature)

    def _measured(self, send_ms: float) -> None:
        """Writes how long the provider's request took on the telemetry
        RoomKit's channel handed the provider."""
        telemetry = getattr(self, "_telemetry", None) or NoopTelemetryProvider()
        telemetry.record_metric(
            "roomkit.delivery.send_ms",
            send_ms,
            unit="ms",
            attributes={"provider": self._name},
        )

    async def close(self) -> None:
        """Release what the provider holds. It never raises: where nothing
        can be released any more, in a forked child or once the interpreter
        is exiting, it does nothing."""
        if _process.forked():
            return
        _process.start()
        with suppress(RuntimeError):
            await self._native.close()


def webhook_reader(
    vendor: str, *batch_path: str
) -> Callable[[dict[str, Any], str], list[InboundMessage]]:
    """The vendor's ``parse_messenger_webhook(payload, channel_id)``: the
    messages a webhook brings, received on ``channel_id``. Batched readers
    name the entries and events fields for the audit copy."""

    def parse(payload: dict[str, Any], channel_id: str) -> list[InboundMessage]:
        """The messages a Messenger webhook of the vendor brings, received on
        ``channel_id``, as RoomKit's function of the same name reads them.
        Check the webhook's signature first: the endpoint is public, and a
        forged payload reads as well as the vendor's."""
        _process.start()
        read = _native.messenger_webhook(vendor, json.dumps(payload), channel_id)
        messages = json.loads(read)
        if batch_path:
            entries, events = batch_path
            # Preserve integers outside the native JSON range. The native
            # reader validated the batch and emits text messages in order.
            # Message IDs are optional and can repeat.
            originals = (
                event
                for entry in payload.get(entries, [])
                for event in entry.get(events, [])
                if isinstance(event.get("message"), dict) and "text" in event["message"]
            )
            for message, original in zip(messages, originals, strict=True):
                message["raw_payload"] = deepcopy(original)
                message["metadata"]["timestamp"] = deepcopy(original.get("timestamp", 0))
                message["metadata"]["recipient_id"] = deepcopy(
                    original.get("recipient", {}).get("id", "")
                )
        return [InboundMessage.model_validate(message) for message in messages]

    return parse
