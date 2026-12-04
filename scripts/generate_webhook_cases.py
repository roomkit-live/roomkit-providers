#!/usr/bin/env python3
"""Write what RoomKit's Python webhook provider sends and reads, case by
case, in two fixtures.

- ``python_webhook_cases.json``: each case builds ``WebhookHTTPProvider``
  and runs its ``send`` once against a fake of the webhook
  (``httpx2.MockTransport`` in place of the transport of the client the
  provider makes: nothing leaves this script), and records the
  configuration, the request, each HTTP request and the answer the fake gave
  it, and what Python gave: its ``ProviderResult`` or the error it raised,
  and the measures it wrote on the telemetry a channel hands it
  (``webhook_cases.py``).
- ``python_webhook_inbound_cases.json``: what ``parse_http_webhook`` makes
  of the JSON a caller posts (``webhook_inbound_cases.py``).

The configuration checks its URL by resolving its host: ``socket.getaddrinfo``
is replaced by the table ``ANSWERS``, which the send fixture carries, so a
replay resolves from it too and no lookup leaves this script.

Run it in the environment its ``PINS_FILE`` pins,
``scripts/messaging_capture_requirements.txt``. Each fixture records the
versions and the commit of ``roomkit`` it was written from.
"""

from __future__ import annotations

import asyncio
import socket
from pathlib import Path
from typing import Any

import httpx2
import webhook_inbound_cases
from capture_pins import pins_header
from roomkit.models.delivery import ProviderResult
from roomkit.providers.http import HTTPProviderConfig, WebhookHTTPProvider, parse_http_webhook
from sms_capture import given, inbound_run, write_fixture
from webhook_cases import CASES
from wire_capture import (
    Case,
    Measures,
    Wire,
    delivered_event,
    error_form,
    prepare,
    request_form,
    send_case,
)

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
FIXTURES = REPOSITORY / "crates/roomkit-providers-webhook/tests/fixtures"
GENERATOR = "scripts/generate_webhook_cases.py"

PUBLIC = "93.184.216.34"

# The addresses each name a case's URL holds resolves to; None for a name
# with no answer. A name outside the table fails the run.
ANSWERS: dict[str, list[str] | None] = {
    "hooks.example.com": [PUBLIC],
    "inside.example": ["10.0.0.5"],
    "nowhere.example": None,
}

SEND_NOTES = {
    "environment": "No variable of the environment is read by the provider.",
    "config": (
        "The keyword arguments of HTTPProviderConfig. Every secret is a placeholder. The "
        "configuration resolves its URL's host: answers holds what the resolver gave each "
        "name, null for a name with no answer."
    ),
    "request": (
        "What the channel hands send(event, to): the content and the metadata of the event "
        "the room delivers (an agent's message in room-1, from the channel agent) and the "
        "recipient."
    ),
    "exchanges.request": (
        "What Python sent, request by request: the method, the whole URL, the JSON body as "
        "an object, and the headers the provider decides: content-type, accept, "
        "x-roomkit-signature (the HMAC of the body as sent) and each header the "
        "configuration names (in lower case), each null where it was not sent, values sent "
        "twice joined by ', '. timeouts holds, in seconds, how long the request may wait "
        "to connect, for a read, for a write and for a connection of the pool."
    ),
    "expected": (
        "result is the ProviderResult send returned, dumped as JSON; error is what it "
        "raised, or what the configuration raised before any provider was built. measures "
        "are the measures send wrote on the telemetry it was handed: name, unit and "
        "attributes, the value (a duration) left out."
    ),
}

INBOUND_NOTES = {
    "request": (
        "payload is the body a caller posted, as the application decoded it, a JSON object; "
        "channel_id is the channel the message is said to come from."
    ),
    "parse": (
        "message is the InboundMessage parse_http_webhook gave, dumped as JSON; error is "
        "what it raised. No port reproduces Python's classes: a replay compares that it "
        "failed, and its words where it chooses to."
    ),
}

KEPT = ("content-type", "accept", "x-roomkit-signature")


def resolved(host: str, port: Any, *args: Any, **kwargs: Any) -> list[Any]:
    """``socket.getaddrinfo`` from ``ANSWERS``: a literal address as itself."""
    try:
        socket.inet_pton(socket.AF_INET6 if ":" in host else socket.AF_INET, host)
        addresses: list[str] | None = [host]
    except OSError:
        if host not in ANSWERS:
            raise AssertionError(f"no answer for {host!r} in the table") from None
        addresses = ANSWERS[host]
    if addresses is None:
        raise socket.gaierror(socket.EAI_NONAME, "Name or service not known")
    family = {True: socket.AF_INET6, False: socket.AF_INET}
    return [(family[":" in a], socket.SOCK_STREAM, 6, "", (a, port or 0)) for a in addresses]


def recorder(config: dict[str, Any]) -> Any:
    """How a request of a case of ``config`` is written: the headers the
    provider decides."""
    names = [*KEPT, *(name.lower() for name in config.get("headers", {}))]
    kept = list(dict.fromkeys(names))

    def sent(request: httpx2.Request) -> dict[str, Any]:
        headers = {name: request.headers.get(name) for name in kept}
        return request_form(request, headers)

    return sent


def construct(config: dict[str, Any]) -> WebhookHTTPProvider:
    return WebhookHTTPProvider(HTTPProviderConfig(**config))


async def outcome(provider: WebhookHTTPProvider, request: dict[str, Any]) -> dict[str, Any]:
    """What ``send`` gives for ``request``, its event carrying the request's
    metadata, or the error it raised, and the measures it wrote."""
    measures = Measures()
    provider._telemetry = measures
    event = delivered_event(request["content"])
    event = event.model_copy(update={"metadata": request["metadata"]})
    written: dict[str, Any]
    try:
        result: ProviderResult = await provider.send(event, request["to"])
        written = {"result": result.model_dump(mode="json")}
    except Exception as failed:
        written = {"error": error_form(failed)}
    written["measures"] = measures.written
    return written


def send(case: Case) -> dict[str, Any]:
    async def run() -> dict[str, Any]:
        wire = Wire(case.name, case.replies, recorder(case.config), http=httpx2)
        return await send_case(case, wire, lambda: construct(case.config), outcome)

    return asyncio.run(run())


def read(request: dict[str, Any]) -> dict[str, Any]:
    """What the parser makes of an inbound request: its message."""
    payload, channel = request["payload"], request["channel_id"]

    def message(read: Any) -> dict[str, Any]:
        return {"message": read.model_dump(mode="json")}

    return {"parse": given(lambda: parse_http_webhook(payload, channel), message)}


def main() -> None:
    pinned = pins_header(PINS_FILE)
    prepare(httpx2, "ROOMKIT_WEBHOOK_")
    socket.getaddrinfo = resolved  # type: ignore[assignment]
    FIXTURES.mkdir(parents=True, exist_ok=True)
    notes = {**SEND_NOTES, "answers": ANSWERS}
    write_fixture(
        FIXTURES / "python_webhook_cases.json",
        REPOSITORY,
        GENERATOR,
        notes,
        CASES,
        send,
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_webhook_inbound_cases.json",
        REPOSITORY,
        GENERATOR,
        INBOUND_NOTES,
        webhook_inbound_cases.CASES,
        lambda case: inbound_run(case, read),
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )


if __name__ == "__main__":
    main()
