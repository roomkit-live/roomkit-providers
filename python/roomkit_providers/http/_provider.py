"""A RoomKit HTTP webhook provider over any HTTP provider the native module
holds, and the reader of a vendor's webhook.

What RoomKit asks of an HTTP provider is translated here, once, for every
HTTP provider the native module holds. A send builds what it posts as
RoomKit's provider builds it: the body, the JSON ``build_payload`` makes of
the event, written by Python's JSON writer, and the headers ``build_headers``
makes of that body. A subclass overrides either to send another shape or to
sign another way, as it overrides RoomKit's. The native provider posts both
and reads the answer: every outcome is RoomKit's ``ProviderResult``, a
refusal among them. How long the request took is written on the telemetry
RoomKit's channel hands the provider (``roomkit.delivery.send_ms``), as
RoomKit's own provider writes it.

A vendor's Python provider takes its configuration alone; its webhook
reader is a module function made here (``webhook_reader``), which gives the
message a webhook brings.
"""

from __future__ import annotations

import hashlib
import hmac
import json
import re
from collections.abc import Callable
from contextlib import suppress
from copy import deepcopy
from typing import Any, ClassVar

import httpx2
from pydantic import BaseModel
from roomkit.models import InboundMessage, ProviderResult, RoomEvent
from roomkit.providers.http import HTTPProvider as RoomKitHTTPProvider
from roomkit.telemetry import NoopTelemetryProvider

from .. import _native, _process
from .._event_text import extract_event_text
from ..llm._failure import failing_as_roomkit
from ..llm._transport import serving
from ._config import Config, Veiled

# The header a body's signature is sent in, when a secret is set.
SIGNATURE_HEADER = "X-RoomKit-Signature"
# What a send after `close` raises: the words of RoomKit's provider, whose
# closed client refuses the request.
CLOSED = "Cannot send a request, as the client has been closed."


def _delivery_error(error: Exception) -> str | None:
    """Preserve transport error categories without exposing URLs or credentials."""
    if isinstance(error, httpx2.TimeoutException):
        return "timeout"
    if isinstance(error, httpx2.ConnectError):
        # Retain the OS diagnostic only when it contains no address or other context.
        if re.fullmatch(r"\[Errno -?[0-9]{1,5}\] Connection refused", str(error)):
            return str(error)
        return "ConnectError"
    if isinstance(error, httpx2.ReadError):
        return "ReadError"
    if isinstance(error, httpx2.WriteError):
        return "WriteError"
    return None


class Provider[C: BaseModel](RoomKitHTTPProvider):
    """A RoomKit HTTP provider over an HTTP provider the native module
    holds.

    Its name comes from the native provider, read once, when it is built. A
    vendor's class is one statement, which names its configuration::

        class Vendor(Provider[VendorConfig | RoomKitVendorConfig], config=VendorConfig):
            ...

    A host's subclass of a vendor's class shapes what it sends by
    overriding ``build_payload`` and ``build_headers``, and reads its
    settings through ``config``.
    """

    _configured_by: ClassVar[type[Config]]
    """The provider's configuration, which names its vendor."""

    _a_host_s: ClassVar[bool] = False
    """Whether the class is a host's subclass of a vendor's class, which
    RoomKit names by its class."""

    def __init_subclass__(cls, *, config: type[Config] | None = None, **kwargs: Any) -> None:
        super().__init_subclass__(**kwargs)
        if config is None:
            if not hasattr(cls, "_configured_by"):
                raise TypeError("an HTTP provider's class names its configuration (config=...)")
            cls._a_host_s = True
            return
        cls._configured_by = config

    def __init__(self, config: C, *, transport: httpx2.AsyncBaseTransport | None = None) -> None:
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
        if transport is not None and not isinstance(transport, httpx2.AsyncBaseTransport):
            raise TypeError("transport must be an httpx2.AsyncBaseTransport")
        _process.enter()
        with failing_as_roomkit():
            native = veiled.native_http(transport=transport is not None)
        self._http = None
        if transport is not None:
            # A webhook can carry host-defined secrets. Never forward them to a redirect.
            self._http = httpx2.AsyncClient(
                transport=transport,
                trust_env=False,
                follow_redirects=False,
                timeout=httpx2.Timeout(config.timeout, connect=config.connect_timeout),
            )
        self._config = veiled.held()
        self._closed = False
        self._hold(native)

    def _hold(self, native: _native._HTTPProvider) -> None:
        """Hold `native`, and the name it gives itself."""
        self._native = native
        self._name = native.name

    @property
    def name(self) -> str:
        """The name RoomKit records the provider under: its own class's in
        RoomKit, which it takes the place of. A host's subclass is named as
        RoomKit names one, by its class."""
        if type(self)._a_host_s:
            return super().name
        return self._name

    @property
    def config(self) -> C:
        """The provider's configuration, as it was given: the URL, the
        secret, the headers."""
        return self._config

    async def send(self, event: RoomEvent, to: str) -> ProviderResult:
        """Post ``event`` for the recipient ``to``, the one the channel's
        binding names, to the webhook: the body ``build_payload`` makes of
        it, with the headers ``build_headers`` makes of the body. An event
        with no text to send posts nothing: its result says
        ``empty_message``, final (``retryable`` false), as RoomKit's
        provider refuses it. Every outcome is a result, an answer of success
        whatever its body says; a send once the provider is closed raises
        ``RuntimeError``, as RoomKit's does."""
        text = extract_event_text(event)
        if not text:
            return ProviderResult(
                success=False, error="empty_message", metadata={"retryable": False}
            )
        body = json.dumps(self.build_payload(event, to, text))
        headers = self.build_headers(body)
        if self._closed:
            raise RuntimeError(CLOSED)
        _process.start()
        with failing_as_roomkit():
            # Each call owns its failure, even when several sends overlap.
            failures: list[str | None] = []

            def failed(error: Exception) -> None:
                failures.append(_delivery_error(error))

            async with serving(None, self._name, self._http, on_error=failed) as asks:
                given, send_ms = await self._native.post(body, list(headers.items()), asks)
            # The measure is written first, as RoomKit's own providers write
            # it.
            for measured in send_ms:
                self._measured(measured)
            if isinstance(given, BaseException):
                raise given
        result = ProviderResult.model_validate_json(given)
        if not result.success and failures and failures[-1]:
            return result.model_copy(update={"error": failures[-1]})
        return result

    def build_payload(self, event: RoomEvent, to: str, text: str) -> dict[str, Any]:
        """The JSON body sent for *event* to *to*, *text* its extracted text.

        RoomKit's envelope by default: recipient, channel, room, the text as
        content, and the event's metadata. Override it to send another shape.
        """
        return {
            "recipient_id": to,
            "channel_id": event.source.channel_id,
            "room_id": event.room_id,
            "content": {"type": "text", "body": text},
            "metadata": event.metadata or {},
        }

    def build_headers(self, body: str) -> dict[str, str]:
        """The request headers for *body*, the serialized payload.

        ``Content-Type``, the configured headers, and an
        ``X-RoomKit-Signature`` (HMAC-SHA256 of *body*) when a secret is set.
        Override it to sign another way.
        """
        headers: dict[str, str] = {
            "Content-Type": "application/json",
            **self._config.headers,
        }
        if self._config.secret is not None:
            signature = hmac.new(
                self._config.secret.get_secret_value().encode(),
                body.encode(),
                hashlib.sha256,
            ).hexdigest()
            headers[SIGNATURE_HEADER] = signature
        return headers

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
        """Release what the provider holds: a send after it raises. It never
        raises: where nothing can be released any more, in a forked child or
        once the interpreter is exiting, it does nothing."""
        if self._closed:
            return
        self._closed = True
        if _process.forked():
            return
        _process.start()
        try:
            with suppress(RuntimeError):
                await self._native.close()
        finally:
            if self._http is not None:
                await self._http.aclose()


def webhook_reader(vendor: str) -> Callable[[dict[str, Any], str], InboundMessage]:
    """The vendor's ``parse_http_webhook(payload, channel_id)``: the message
    a webhook brings, received on ``channel_id``."""

    def parse(payload: dict[str, Any], channel_id: str) -> InboundMessage:
        """The message a caller posts to an application's webhook endpoint,
        received on ``channel_id``, as RoomKit's function of the same name
        reads it: from ``sender_id``, of the text ``body``. The endpoint is
        the application's: check who posts to it before reading what is
        posted."""
        _process.start()
        if not isinstance(payload, dict):
            raise TypeError("payload must be a dict")
        # Keep the JSON validation and an independent snapshot. Python
        # preserves the integer precision of the original JSON document.
        snapshot = json.loads(json.dumps(payload, allow_nan=False))
        # Only the routing fields need a native JSON round trip. Preserve
        # opaque identifiers beyond the native JSON number range (RFC §5.2).
        envelope = {k: snapshot[k] for k in ("sender_id", "body", "external_id") if k in snapshot}
        metadata = snapshot.get("metadata", {})
        if not isinstance(metadata, dict):
            raise ValueError("the webhook's metadata is no object")
        read = _native.http_webhook(vendor, json.dumps(envelope), channel_id)
        message = InboundMessage.model_validate_json(read)
        return message.model_copy(update={"metadata": deepcopy(metadata), "raw_payload": snapshot})

    return parse
