"""A RoomKit SMS provider over any SMS provider of the contract (RFC
Appendix A.1), and the readers of a vendor's webhook.

What RoomKit asks of an SMS provider is translated here, once, for every
SMS provider the native module holds: the event crosses as JSON with the
recipient and the sender; the result comes back as RoomKit's
``ProviderResult``, a refusal among them; an error the provider raised in
place of a result as RoomKit's ``ProviderError``. How long the provider's
request took, when it measured one, is written on the telemetry RoomKit's
channel hands the provider (``roomkit.delivery.send_ms``), as RoomKit's own
providers write it.

What a vendor's Python provider has of its own is stated by its class
statement, never written in its module: the arguments its constructor and
its signature check take beside RoomKit's (``keys=``, ``verify=``), each
written as ``inspect`` writes a parameter, and whether it joins the two
webhooks of a split MMS (``mms=True``). Its methods take exactly those
arguments, as RoomKit's provider of the vendor does. A vendor's webhook
readers are module functions made here (``webhook_reader``,
``webhook_meta_reader``).
"""

from __future__ import annotations

import ast
import asyncio
import inspect
import json
import logging
from collections.abc import Awaitable, Callable
from contextlib import suppress
from datetime import datetime
from typing import Any, ClassVar, Self

from pydantic import BaseModel
from roomkit.models.delivery import InboundMessage, ProviderResult
from roomkit.models.event import RoomEvent
from roomkit.providers.sms import SMSProvider as RoomKitSMSProvider
from roomkit.providers.sms import WebhookMeta
from roomkit.telemetry.noop import NoopTelemetryProvider

from .. import _native, _process
from ..llm._failure import failing_as_roomkit
from ._config import Config, Veiled

logger = logging.getLogger("roomkit_providers.sms")

_P = inspect.Parameter

# How long the first part of a split MMS waits for the rest unless
# configured: RoomKit's ``timeout_seconds=5.0``.
_MMS_TIMEOUT_SECONDS = 5.0


def _parameters(written: tuple[str, ...]) -> list[inspect.Parameter]:
    """The parameters `written` states, each as ``inspect`` writes one:
    ``name=default``, a literal default, and ``*`` before those that are
    keywords alone."""
    parameters: list[inspect.Parameter] = []
    kind = _P.POSITIONAL_OR_KEYWORD
    for parameter in written:
        if parameter == "*":
            kind = _P.KEYWORD_ONLY
            continue
        name, equals, default = parameter.partition("=")
        if not equals:
            raise TypeError(f"a parameter a class states has a default ({parameter})")
        parameters.append(_P(name, kind, default=ast.literal_eval(default)))
    return parameters


def _signature(first: list[str], *rest: inspect.Parameter) -> inspect.Signature:
    """A signature of the positional parameters `first`, then `rest`."""
    return inspect.Signature([_P(name, _P.POSITIONAL_OR_KEYWORD) for name in first] + list(rest))


def _bound(signature: inspect.Signature, args: Any, kwargs: Any) -> dict[str, Any]:
    """The arguments `args` and `kwargs` give `signature`, defaults
    included: a call it refuses raises Python's ``TypeError``."""
    bound = signature.bind(*args, **kwargs)
    bound.apply_defaults()
    return dict(bound.arguments)


def _webhook_meta_of(given: str) -> WebhookMeta:
    """RoomKit's ``WebhookMeta`` of the JSON form a native reader gave."""
    read = json.loads(given)
    timestamp = read.get("timestamp")
    return WebhookMeta(
        provider=read["provider"],
        sender=read["sender"],
        recipient=read["recipient"],
        body=read["body"],
        external_id=read.get("external_id"),
        timestamp=None if timestamp is None else datetime.fromisoformat(timestamp),
        raw=read.get("raw") or {},
        media_urls=read.get("media_urls") or [],
        direction=read.get("direction"),
        event_type=read.get("event_type"),
    )


def _logged(task: asyncio.Task[Any]) -> None:
    """Logs what a timer of a split MMS raised: no one awaits it."""
    if not task.cancelled() and task.exception() is not None:
        logger.error("a split MMS's timer failed", exc_info=task.exception())


class Provider[C: BaseModel](RoomKitSMSProvider):
    """A RoomKit SMS provider over an SMS provider the native module holds.

    Its name and its sender come from the native provider, read once, when
    it is built. A vendor's class is one statement, which names its
    configuration and what it takes of its own::

        class Vendor(
            Provider[VendorConfig | RoomKitVendorConfig],
            config=VendorConfig,
            keys=("public_key=None",),
            verify=("*", "tolerance_seconds=300"),
            mms=True,
        ):
            ...
    """

    _configured_by: ClassVar[type[Config]]
    """The provider's configuration, which names its vendor."""
    _built_with: ClassVar[inspect.Signature] = _signature(["self", "config"])
    """What the constructor takes."""
    _verified_with: ClassVar[inspect.Signature] = _signature(
        ["self", "payload", "signature"], _P("timestamp", _P.POSITIONAL_OR_KEYWORD, default=None)
    )
    """What the signature check takes."""

    def __init_subclass__(
        cls,
        *,
        config: type[Config] | None = None,
        keys: tuple[str, ...] = (),
        verify: tuple[str, ...] = (),
        mms: bool = False,
        **kwargs: Any,
    ) -> None:
        super().__init_subclass__(**kwargs)
        if config is None:
            if not hasattr(cls, "_configured_by"):
                raise TypeError("an SMS provider's class names its configuration (config=...)")
            return
        cls._configured_by = config
        cls._built_with = _signature(["self", "config"], *_parameters(keys))
        timestamp = _P("timestamp", _P.POSITIONAL_OR_KEYWORD, default=None)
        cls._verified_with = _signature(
            ["self", "payload", "signature"], timestamp, *_parameters(verify)
        )
        cls.__init__ = _building(cls._built_with)  # type: ignore[assignment]
        cls.verify_signature = _verifying(cls._verified_with)  # type: ignore[method-assign]
        if mms:
            cls.configure_mms = _configure_mms  # type: ignore[attr-defined]
            cls.parse_inbound = _parse_inbound  # type: ignore[attr-defined]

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
            native = config.native_sms(options)
        self._config = config.held()
        self._hold(native)

    @classmethod
    def _over(cls, native: _native._SmsProvider) -> Self:
        """A provider over a native provider already built: for the tests of
        the crossing, which script one."""
        provider = cls.__new__(cls)
        provider._hold(native)
        return provider

    def _hold(self, native: _native._SmsProvider) -> None:
        """Hold `native`, the name and the sender it gives itself."""
        self._native = native
        self._name = native.name
        self._from_number = native.from_number
        self._mms_timeout_seconds = _MMS_TIMEOUT_SECONDS
        self._mms_on_timeout: Callable[[InboundMessage], Awaitable[None] | None] | None = None

    @property
    def name(self) -> str:
        """The name RoomKit records the provider under: its own class's in
        RoomKit, which it takes the place of."""
        return self._name

    @property
    def from_number(self) -> str:
        """The number a message is sent from when its send names none."""
        return self._from_number

    async def send(self, event: RoomEvent, to: str, from_: str | None = None) -> ProviderResult:
        """Send ``event`` to ``to``, from ``from_``, the configuration's
        number where it names none: what the vendor makes of that is its
        own, as RoomKit's provider of the vendor makes it."""
        _process.start()
        with failing_as_roomkit():
            given, send_ms = await self._native.send(event.model_dump_json(), to, from_)
            # A provider may measure its requests and fail after them: the
            # measures are written first, as RoomKit's own providers write
            # them, one for each request (a text sent in parts).
            for measured in send_ms:
                self._measured(measured)
            if isinstance(given, BaseException):
                raise given
        return ProviderResult.model_validate_json(given)

    def verify_signature(
        self, payload: bytes, signature: str, timestamp: str | None = None
    ) -> bool:
        """Whether ``signature`` signs ``payload``, as the vendor checks it;
        what it raises is what RoomKit's provider of the vendor raises."""
        return _verifying(type(self)._verified_with)(self, payload, signature, timestamp)

    def _measured(self, send_ms: float) -> None:
        """Writes how long one of the provider's requests took on the
        telemetry RoomKit's channel handed the provider."""
        telemetry = getattr(self, "_telemetry", None) or NoopTelemetryProvider()
        telemetry.record_metric(
            "roomkit.delivery.send_ms",
            send_ms,
            unit="ms",
            attributes={"provider": self._name},
        )

    async def _timed(self, key: str) -> None:
        """The timer of the first part kept under `key`: once the configured
        time has passed, its text alone is handed to ``on_timeout``, or
        dropped with a warning, if the rest did not come meanwhile."""
        await asyncio.sleep(self._mms_timeout_seconds)
        given = self._native.take_timed_out(key)
        if given is None:
            return
        message = InboundMessage.model_validate_json(given)
        on_timeout = self._mms_on_timeout
        if on_timeout is None:
            logger.warning(
                "split MMS timeout: discarding an orphaned text "
                "(set on_timeout via configure_mms to handle this)"
            )
            return
        handed = on_timeout(message)
        if inspect.iscoroutine(handed):
            await handed

    async def close(self) -> None:
        """Release what the provider holds. It never raises: where nothing
        can be released any more, in a forked child or once the interpreter
        is exiting, it does nothing."""
        if _process.forked():
            return
        _process.start()
        with suppress(RuntimeError):
            await self._native.close()


def _building(signature: inspect.Signature) -> Callable[..., None]:
    """The constructor of a class whose constructor takes `signature`."""

    def __init__(self: Provider[Any], *args: Any, **kwargs: Any) -> None:  # noqa: N807
        """Build the provider of ``config``, the provider's own
        configuration or RoomKit's of the same provider, with what its class
        takes beside it. The configuration is read once, here."""
        given = _bound(signature, (self, *args), kwargs)
        given.pop("self")
        config = given.pop("config")
        self._build(config, given)

    __init__.__signature__ = signature  # type: ignore[attr-defined]
    return __init__


def _verifying(signature: inspect.Signature) -> Callable[..., bool]:
    """The signature check of a class whose check takes `signature`."""

    def verify_signature(self: Provider[Any], *args: Any, **kwargs: Any) -> bool:
        """Whether ``signature`` signs ``payload``, as the vendor checks it,
        the request's timestamp and the vendor's own arguments beside them;
        what it raises is what RoomKit's provider of the vendor raises."""
        given = _bound(signature, (self, *args), kwargs)
        payload, signature_given = given.pop("payload"), given.pop("signature")
        given.pop("self")
        _process.start()
        return self._native.verify_signature(payload, signature_given, json.dumps(given))

    verify_signature.__signature__ = signature  # type: ignore[attr-defined]
    return verify_signature


def _configure_mms(
    self: Provider[Any],
    *,
    timeout_seconds: float = _MMS_TIMEOUT_SECONDS,
    on_timeout: Callable[[InboundMessage], Awaitable[None] | None] | None = None,
) -> None:
    """How the provider joins the two webhooks of a split MMS: how long a
    first part waits for the rest, and what its text alone is handed to if
    the rest never comes (with none, it is dropped and a warning logged)."""
    self._mms_timeout_seconds = timeout_seconds
    self._mms_on_timeout = on_timeout


def _parse_inbound(
    self: Provider[Any], payload: dict[str, Any], channel_id: str
) -> InboundMessage | None:
    """The message a webhook brings, received on ``channel_id``, or None
    for the first part of a split MMS, kept until the rest comes. Its timer
    runs on the event loop running the call; with none running, the part
    waits for the rest however long it takes."""
    _process.start()
    with failing_as_roomkit():
        given, kept = self._native.parse_inbound(json.dumps(payload), channel_id)
    if kept is None:
        return InboundMessage.model_validate_json(given)
    with suppress(RuntimeError):
        timer = asyncio.get_running_loop().create_task(self._timed(kept))
        timer.add_done_callback(_logged)
    return None


def webhook_reader(vendor: str, *keywords: str) -> Callable[..., InboundMessage]:
    """The vendor's ``parse_<vendor>_webhook(payload, channel_id, ...)``:
    the message a webhook brings, received on ``channel_id``, the vendor's
    own keywords `keywords` written as ``inspect`` writes a parameter."""
    signature = _signature(["payload", "channel_id"], *_parameters(keywords))

    def parse(*args: Any, **kwargs: Any) -> InboundMessage:
        """The message a webhook of the vendor brings, received on
        ``channel_id``, as RoomKit's function of the same name reads it.
        Check the webhook's signature first: the endpoint is public, and a
        forged payload reads as well as the vendor's."""
        given = _bound(signature, args, kwargs)
        payload, channel_id = given.pop("payload"), given.pop("channel_id")
        _process.start()
        read = _native.sms_webhook(vendor, json.dumps(payload), channel_id, json.dumps(given))
        return InboundMessage.model_validate_json(read)

    parse.__signature__ = signature  # type: ignore[attr-defined]
    return parse


def webhook_meta_reader(vendor: str) -> Callable[[dict[str, Any]], WebhookMeta]:
    """The vendor's reader of a webhook's ``WebhookMeta``: what a webhook
    says, normalized."""

    def extract(payload: dict[str, Any]) -> WebhookMeta:
        """What a webhook of the vendor says, normalized as RoomKit's
        ``WebhookMeta``, as RoomKit's function of the same name reads it."""
        _process.start()
        return _webhook_meta_of(_native.sms_webhook_meta(vendor, json.dumps(payload)))

    return extract
