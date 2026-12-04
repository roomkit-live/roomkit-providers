#!/usr/bin/env python3
"""Write what RoomKit's Python SendGrid provider sends and reads, case by case.

Each case builds ``SendGridProvider`` and runs its ``send`` once against a
fake of SendGrid's Mail Send API (``httpx2.MockTransport`` in place of the
transport of the client the provider makes: nothing leaves this script), and
records the configuration, the request, each HTTP request and the answer the
fake gave it, and what Python gave: its ``ProviderResult`` or the error it
raised, and the measures it wrote on the telemetry a channel hands it.

Run it in the environment its ``PINS_FILE`` pins,
``scripts/messaging_capture_requirements.txt``. The fixture records the
versions and the commit of ``roomkit`` it was written from.
"""

from __future__ import annotations

import asyncio
from pathlib import Path
from typing import Any

import httpx2
from capture_pins import pins_header
from roomkit.providers.sendgrid import SendGridConfig, SendGridProvider
from sendgrid_email_cases import CASES
from wire_capture import (
    Case,
    Wire,
    email_case,
    fixture_of,
    named_key,
    prepare,
    request_form,
    unique_names,
    write,
)

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
FIXTURE = (
    REPOSITORY / "crates/roomkit-providers-sendgrid/tests/fixtures/python_sendgrid_email_cases.json"
)

# The headers the provider decides: the key, the body's type, and what httpx2
# accepts by default.
KEPT_HEADERS = ("authorization", "content-type", "accept")

NOTES = {
    "environment": "Every SENDGRID_* variable of the environment is removed before a case runs.",
    "config": "The keyword arguments of SendGridConfig. The key is a placeholder.",
    "request": (
        "What the channel hands send(event, to, from_, subject): the content of the event "
        "the room delivers (an agent's message in room-1), the recipient, and the sender "
        "and subject, null where the channel passes none."
    ),
    "exchanges.request": (
        "What Python sent: the method, the whole URL, the body as JSON with its members in "
        "the order sent, and the headers the provider decides: authorization, the key "
        "replaced by <config key>, content-type and accept, each null where it was not "
        "sent. timeouts holds, in seconds, how long the request may wait to connect, for "
        "a read, for a write and for a connection of the pool."
    ),
    "expected": (
        "result is the ProviderResult send returned, dumped as JSON; error is what it "
        "raised, or what the configuration raised before any provider was built. "
        "measures are the measures send wrote on the telemetry it was handed: name, unit "
        "and attributes, the value (a duration) left out."
    ),
}


def sent(request: httpx2.Request) -> dict[str, Any]:
    """``request`` as the fixture writes it."""
    headers = {name: request.headers.get(name) for name in KEPT_HEADERS}
    headers["authorization"] = named_key(headers["authorization"])
    return request_form(request, headers)


async def run(case: Case) -> dict[str, Any]:
    """One case, as the fixture writes it."""
    wire = Wire(case.name, case.replies, sent, http=httpx2)
    return await email_case(case, wire, lambda: SendGridProvider(SendGridConfig(**case.config)))


def main() -> None:
    pinned = pins_header(PINS_FILE)
    prepare(httpx2, "SENDGRID_")
    unique_names(CASES)
    cases = [asyncio.run(run(case)) for case in CASES]
    generator = "scripts/generate_sendgrid_email_cases.py"
    fixture = fixture_of(generator, httpx2, NOTES, cases, http=httpx2, pinned=pinned)
    write(FIXTURE, REPOSITORY, fixture, httpx2, http=httpx2)


if __name__ == "__main__":
    main()
