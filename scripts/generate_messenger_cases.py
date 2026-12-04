#!/usr/bin/env python3
"""Write what RoomKit's Python Facebook Messenger provider sends, verifies
and reads, case by case, in three fixtures.

- ``python_messenger_cases.json``: each case builds
  ``FacebookMessengerProvider`` and runs its ``send`` once against a fake of
  the Send API (``httpx2.MockTransport`` in place of the transport of the
  client the provider makes: nothing leaves this script), and records the
  configuration, the request, each HTTP request and the answer the fake gave
  it, and what Python gave: its ``ProviderResult`` or the error it raised,
  and the measures it wrote on the telemetry a channel hands it
  (``messenger_cases.py``).
- ``python_messenger_signature_cases.json``: what ``verify_signature``
  decides of a webhook's body and signature
  (``messenger_signature_cases.py``).
- ``python_messenger_inbound_cases.json``: what ``parse_messenger_webhook``
  makes of a webhook's JSON (``messenger_inbound_cases.py``).

Run it in the environment its ``PINS_FILE`` pins,
``scripts/messaging_capture_requirements.txt``. Each fixture records the
versions and the commit of ``roomkit`` it was written from.
"""

from __future__ import annotations

import asyncio
from pathlib import Path
from typing import Any

import httpx2
import messenger_inbound_cases
import messenger_signature_cases
from capture_pins import pins_header
from messenger_cases import CASES
from roomkit.providers.messenger import (
    FacebookMessengerProvider,
    MessengerConfig,
    parse_messenger_webhook,
)
from sms_capture import (
    SIGNATURE_NOTES,
    given,
    inbound_run,
    payload_of,
    send_notes,
    sent,
    write_fixture,
)
from wire_capture import (
    MULTIPART_PARTS,
    Case,
    Wire,
    case_form,
    error_form,
    messenger_case,
    prepare,
)

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
FIXTURES = REPOSITORY / "crates/roomkit-providers-messenger/tests/fixtures"
GENERATOR = "scripts/generate_messenger_cases.py"

SEND_NOTES = {
    **send_notes(
        "MessengerConfig", "MESSENGER_", f"the JSON body as an object, or {MULTIPART_PARTS}"
    ),
    "request": (
        "What the channel hands send(event, to): the content of the event the room delivers "
        "(an agent's message in room-1) and the recipient."
    ),
}

MESSENGER_SIGNATURE_NOTES = {
    "config": (
        "The keyword arguments of MessengerConfig. The app secret, the key of the signature, "
        "is a placeholder."
    ),
    **SIGNATURE_NOTES,
    "request": (
        "What verify_signature(payload, signature) is passed: payload, the body as it arrived "
        "(its text where it is UTF-8, else its bytes in base64), and signature, the "
        "X-Hub-Signature-256 header's value."
    ),
}

INBOUND_NOTES = {
    "request": (
        "payload is the webhook's body as the application decoded it, a JSON object; "
        "channel_id is the channel the messages are said to come from."
    ),
    "parse": (
        "messages is the list of InboundMessage parse_messenger_webhook gave, each dumped as "
        "JSON; error is what it raised. No port reproduces Python's classes: a replay "
        "compares that it failed, and its words where it chooses to."
    ),
}


def construct(config: dict[str, Any]) -> FacebookMessengerProvider:
    return FacebookMessengerProvider(MessengerConfig(**config))


def send(case: Case) -> dict[str, Any]:
    async def run() -> dict[str, Any]:
        wire = Wire(case.name, case.replies, sent, http=httpx2)
        return await messenger_case(case, wire, lambda: construct(case.config))

    return asyncio.run(run())


def signature(case: Case) -> dict[str, Any]:
    """What ``verify_signature(payload, signature)`` decides of the case's
    request, or the error it raised."""
    provider = construct(case.config)
    signed = case.request
    try:
        decided = provider.verify_signature(payload_of(signed["payload"]), signed["signature"])
        expected: dict[str, Any] = {"result": decided}
    except Exception as failed:
        expected = {"error": error_form(failed)}
    finally:
        asyncio.run(provider.close())
    turn: dict[str, Any] = {"request": case.request, "expected": expected}
    if "error" in expected:
        turn["compare"] = {"exactly": [], "message": "python"}
    return case_form(case, {}, [turn])


def read(request: dict[str, Any]) -> dict[str, Any]:
    """What the parser makes of an inbound request: its messages."""
    payload, channel = request["payload"], request["channel_id"]

    def messages(read: list[Any]) -> dict[str, Any]:
        return {"messages": [message.model_dump(mode="json") for message in read]}

    return {"parse": given(lambda: parse_messenger_webhook(payload, channel), messages)}


def main() -> None:
    pinned = pins_header(PINS_FILE)
    prepare(httpx2, "MESSENGER_")
    write_fixture(
        FIXTURES / "python_messenger_cases.json",
        REPOSITORY,
        GENERATOR,
        SEND_NOTES,
        CASES,
        send,
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_messenger_signature_cases.json",
        REPOSITORY,
        GENERATOR,
        MESSENGER_SIGNATURE_NOTES,
        messenger_signature_cases.CASES,
        signature,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_messenger_inbound_cases.json",
        REPOSITORY,
        GENERATOR,
        INBOUND_NOTES,
        messenger_inbound_cases.CASES,
        lambda case: inbound_run(case, read),
        pinned=pinned,
    )


if __name__ == "__main__":
    main()
