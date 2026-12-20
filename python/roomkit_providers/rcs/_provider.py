"""A RoomKit RCS provider over any RCS provider of the contract (RFC
Appendix A.7), and the reader of a vendor's webhook.

What RoomKit asks of an RCS provider is translated here, once, for every
RCS provider the native module holds: the event crosses as JSON with the
recipient and the fallback setting, read as RoomKit's providers read it
(``if fallback:``); the result comes back as RoomKit's
``RCSDeliveryResult``, a refusal among them; an error the provider raised in
place of a result as RoomKit's ``ProviderError``. How long the provider's
request took, when it measured one, is written on the telemetry RoomKit's
channel hands the provider (``roomkit.delivery.send_ms``), as RoomKit's own
providers write it. A check of a number's capability answers, or raises
what RoomKit's provider of the vendor raises (``NotImplementedError`` for a
vendor that checks none).

What a vendor's Python provider has of its own is stated by its class
statement, never written in its module: the arguments its constructor and
its signature check take beside RoomKit's (``keys=``, ``verify=``), each
written as ``inspect`` writes a parameter. Its methods take exactly those
arguments, as RoomKit's provider of the vendor does. A vendor's webhook
reader is a module function made here (``webhook_reader``).
"""

from __future__ import annotations

import inspect
import json
from collections.abc import Callable
from contextlib import suppress
from typing import Any, ClassVar, Self

from pydantic import BaseModel
from roomkit.models import InboundMessage, RoomEvent
from roomkit.providers.rcs import RCSDeliveryResult
from roomkit.providers.rcs import RCSProvider as RoomKitRCSProvider
from roomkit.telemetry import NoopTelemetryProvider

from .. import _native, _process
from .._declared import bound, building, parameters, signature, verifying
from ..llm._failure import failing_as_roomkit
from ._config import Config, Veiled

_P = inspect.Parameter


class Provider[C: BaseModel](RoomKitRCSProvider):
    """A RoomKit RCS provider over an RCS provider the native module holds.

    Its name, its sender and whether it falls back to SMS come from the
    native provider, read once, when it is built. A vendor's class is one
    statement, which names its configuration and what it takes of its
    own::

        class Vendor(
            Provider[VendorConfig | RoomKitVendorConfig],
            config=VendorConfig,
            keys=("public_key=None",),
            verify=("*", "tolerance_seconds=300"),
        ):
            ...
    """

    _configured_by: ClassVar[type[Config]]
    """The provider's configuration, which names its vendor."""
    _built_with: ClassVar[inspect.Signature] = signature(["self", "config"])
    """What the constructor takes."""
    _verified_with: ClassVar[inspect.Signature] = signature(
        ["self", "payload", "signature"], _P("timestamp", _P.POSITIONAL_OR_KEYWORD, default=None)
    )
    """What the signature check takes."""

    def __init_subclass__(
        cls,
        *,
        config: type[Config] | None = None,
        keys: tuple[str, ...] = (),
        verify: tuple[str, ...] = (),
        **kwargs: Any,
    ) -> None:
        super().__init_subclass__(**kwargs)
        if config is None:
            if not hasattr(cls, "_configured_by"):
                raise TypeError("an RCS provider's class names its configuration (config=...)")
            return
        cls._configured_by = config
        cls._built_with = signature(["self", "config"], *parameters(keys))
        timestamp = _P("timestamp", _P.POSITIONAL_OR_KEYWORD, default=None)
        cls._verified_with = signature(
            ["self", "payload", "signature"], timestamp, *parameters(verify)
        )
        cls.__init__ = building(cls._built_with)  # type: ignore[assignment]
        cls.verify_signature = verifying(cls._verified_with)  # type: ignore[method-assign]

    def __init__(self, config: C) -> None:
        self._build(config, {})

    def _build(self, config: C, options: dict[str, Any]) -> None:
        """Build the native provider of `config`, with what the class takes
        beside it, `options`."""
        # From here on no frame holds the configuration as it shows itself.
        config = Veiled(config, type(self)._configured_by)
        if not config.taken():
            raise TypeError(
                "config must be the provider's own configuration, or RoomKit's of the same "
                "provider: one derived from either belongs to another provider"
            )
        _process.enter()
        with failing_as_roomkit():
            native = config.native_rcs(options)
        self._config = config.held()
        self._hold(native)

    @classmethod
    def _over(cls, native: _native._RcsProvider) -> Self:
        """A provider over a native provider already built: for the tests of
        the crossing, which script one."""
        provider = cls.__new__(cls)
        provider._hold(native)
        return provider

    def _hold(self, native: _native._RcsProvider) -> None:
        """Hold `native`, and what it says of itself."""
        self._native = native
        self._name = native.name
        self._sender_id = native.sender_id
        self._supports_fallback = native.supports_fallback

    @property
    def name(self) -> str:
        """The name RoomKit records the provider under: its own class's in
        RoomKit, which it takes the place of."""
        return self._name

    @property
    def sender_id(self) -> str:
        """The sender or agent the provider sends as."""
        return self._sender_id

    @property
    def supports_fallback(self) -> bool:
        """Whether the provider can fall back to SMS."""
        return self._supports_fallback

    async def send(self, event: RoomEvent, to: str, *, fallback: bool = True) -> RCSDeliveryResult:
        """Send ``event`` to ``to``, allowed to fall back to SMS where the
        number cannot take RCS when ``fallback`` holds: what the vendor makes
        of that is its own, as RoomKit's provider of the vendor makes it."""
        _process.start()
        with failing_as_roomkit():
            given, send_ms = await self._native.send(event.model_dump_json(), to, bool(fallback))
            # A provider may measure its request and fail after it: the
            # measure is written first, as RoomKit's own providers write it.
            for measured in send_ms:
                self._measured(measured)
            if isinstance(given, BaseException):
                raise given
        return RCSDeliveryResult.model_validate_json(given)

    async def check_capability(self, phone_number: str) -> bool:
        """Whether ``phone_number`` takes RCS, as the vendor checks it; what
        it raises is what RoomKit's provider of the vendor raises."""
        _process.start()
        with failing_as_roomkit():
            answered = await self._native.check_capability(phone_number)
            if isinstance(answered, BaseException):
                raise answered
        return answered

    def verify_signature(
        self, payload: bytes, signature: str, timestamp: str | None = None
    ) -> bool:
        """Whether ``signature`` signs ``payload``, as the vendor checks it;
        what it raises is what RoomKit's provider of the vendor raises."""
        return verifying(type(self)._verified_with)(self, payload, signature, timestamp)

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


def webhook_reader(vendor: str, *keywords: str) -> Callable[..., InboundMessage]:
    """The vendor's ``parse_<vendor>_rcs_webhook(payload, channel_id, ...)``:
    the message a webhook brings, received on ``channel_id``, the vendor's
    own keywords `keywords` written as ``inspect`` writes a parameter."""
    declared = signature(["payload", "channel_id"], *parameters(keywords))

    def parse(*args: Any, **kwargs: Any) -> InboundMessage:
        """The message an RCS webhook of the vendor brings, received on
        ``channel_id``, as RoomKit's function of the same name reads it.
        Check the webhook's signature first: the endpoint is public, and a
        forged payload reads as well as the vendor's."""
        given = bound(declared, args, kwargs)
        payload, channel_id = given.pop("payload"), given.pop("channel_id")
        _process.start()
        encoded = json.dumps(payload)
        read = _native.rcs_webhook(vendor, encoded, channel_id, json.dumps(given))
        message = InboundMessage.model_validate_json(read)
        # The native JSON representation may round integers outside the
        # 64-bit range. Preserve the exact request as a separate audit copy.
        return message.model_copy(update={"raw_payload": json.loads(encoded)})

    parse.__signature__ = declared  # type: ignore[attr-defined]
    return parse
