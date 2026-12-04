#!/usr/bin/env python3
"""Write what RoomKit's Python Elastic Email provider sends and reads, case by case.

Each case builds ``ElasticEmailProvider`` and runs its ``send`` once against a
fake of Elastic Email's v2 API (``httpx2.MockTransport`` in place of the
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
from elasticemail_email_cases import CASES
from roomkit.providers.elasticemail import ElasticEmailConfig, ElasticEmailProvider
from wire_capture import (
    MULTIPART_PARTS,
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
    REPOSITORY
    / "crates/roomkit-providers-elasticemail/tests/fixtures/python_elasticemail_email_cases.json"
)

# The headers the provider decides: none for the key, which rides the body,
# the body's type, and what httpx2 accepts by default.
KEPT_HEADERS = ("authorization", "content-type", "accept")

NOTES = {
    "environment": (
        "Every ELASTICEMAIL_* variable of the environment is removed before a case runs."
    ),
    "config": (
        "The keyword arguments of ElasticEmailConfig. The key is a placeholder; it rides "
        "the body, as apikey, written as it was sent."
    ),
    "request": (
        "What the channel hands send(event, to, from_, subject): the content of the event "
        "the room delivers (an agent's message in room-1), the recipient, and the sender "
        "and subject, null where the channel passes none."
    ),
    "exchanges.request": (
        "What Python sent: the method, the whole URL, the body as the pairs of its form in "
        "the order sent, an empty value kept, or, for a form that carries a file, "
        f"{MULTIPART_PARTS}, and the headers the provider decides: "
        "authorization, content-type and accept, each null where it was not sent. "
        "timeouts holds, in seconds, how long the request may wait to connect, for a "
        "read, for a write and for a connection of the pool."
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
    return await email_case(
        case, wire, lambda: ElasticEmailProvider(ElasticEmailConfig(**case.config))
    )


def main() -> None:
    pinned = pins_header(PINS_FILE)
    prepare(httpx2, "ELASTICEMAIL_")
    unique_names(CASES)
    cases = [asyncio.run(run(case)) for case in CASES]
    generator = "scripts/generate_elasticemail_email_cases.py"
    fixture = fixture_of(generator, httpx2, NOTES, cases, http=httpx2, pinned=pinned)
    write(FIXTURE, REPOSITORY, fixture, httpx2, http=httpx2)


if __name__ == "__main__":
    main()
