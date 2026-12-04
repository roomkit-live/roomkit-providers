#!/usr/bin/env python3
"""Write what RoomKit's Python Sinch SMS provider sends, verifies and reads,
case by case, in three fixtures.

- ``python_sinch_sms_cases.json``: each case builds ``SinchSMSProvider`` and
  runs its ``send`` once against a fake of Sinch's XMS API
  (``httpx2.MockTransport`` in place of the transport of the client the provider
  makes: nothing leaves this script), and records the configuration, the
  request, each HTTP request and the answer the fake gave it, and what Python
  gave: its ``ProviderResult`` or the error it raised, and the measures it
  wrote on the telemetry a channel hands it (``sinch_sms_cases.py``).
- ``python_sinch_sms_signature_cases.json``: what ``verify_signature``
  decides of a webhook's body and signature (``sinch_sms_signature_cases.py``).
- ``python_sinch_sms_inbound_cases.json``: what ``parse_sinch_webhook``,
  ``extract_sinch_meta`` and ``extract_sms_meta`` make of a webhook's body, and
  what the meta read converts to (``sinch_sms_inbound_cases.py``).

Run it in the environment its ``PINS_FILE`` pins,
``scripts/messaging_capture_requirements.txt``. Each fixture records the
versions and the commit of ``roomkit`` it was written from.
"""

from __future__ import annotations

import asyncio
from pathlib import Path
from typing import Any

import httpx2
import sinch_sms_inbound_cases
import sinch_sms_signature_cases
from capture_pins import pins_header
from roomkit.providers.sinch import SinchConfig, SinchSMSProvider, parse_sinch_webhook
from roomkit.providers.sms.meta import extract_sinch_meta, extract_sms_meta
from sinch_sms_cases import CASES
from sms_capture import (
    INBOUND_NOTES,
    SIGNATURE_NOTES,
    given,
    inbound_run,
    message_form,
    read_meta,
    send_notes,
    send_run,
    signature_run,
    write_fixture,
)
from wire_capture import Case, prepare

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
FIXTURES = REPOSITORY / "crates/roomkit-providers-sinch/tests/fixtures"
GENERATOR = "scripts/generate_sinch_sms_cases.py"

SEND_NOTES = send_notes(
    "SinchConfig", "SINCH_", "the body as JSON with its members in the order sent"
)

SINCH_SIGNATURE_NOTES = {
    "config": (
        "The keyword arguments of SinchConfig. The API token and the webhook secret, the key "
        "of the signature, are placeholders."
    ),
    **SIGNATURE_NOTES,
    "signature": (
        "Each signature was computed by the cases' script as RoomKit's Python checks one: "
        "the HMAC-SHA1 of the body keyed by the webhook secret, in base64. Cases named so "
        "sign with another secret, or another body."
    ),
}


def construct(config: dict[str, Any]) -> SinchSMSProvider:
    return SinchSMSProvider(SinchConfig(**config))


def send(case: Case) -> dict[str, Any]:
    return asyncio.run(send_run(case, construct))


def read(request: dict[str, Any]) -> dict[str, Any]:
    """What the parser and the reader make of an inbound request; for an
    ``extract_sms_meta`` case, what the reader of the name given makes."""
    payload, channel = request["payload"], request["channel_id"]
    if "provider" in request:
        return {"meta": read_meta(lambda: extract_sms_meta(request["provider"], payload), channel)}
    return {
        "parse": given(lambda: parse_sinch_webhook(payload, channel), message_form),
        "meta": read_meta(lambda: extract_sinch_meta(payload), channel),
    }


def main() -> None:
    pinned = pins_header(PINS_FILE)
    prepare(httpx2, "SINCH_")
    write_fixture(
        FIXTURES / "python_sinch_sms_cases.json",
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
        FIXTURES / "python_sinch_sms_signature_cases.json",
        REPOSITORY,
        GENERATOR,
        SINCH_SIGNATURE_NOTES,
        sinch_sms_signature_cases.CASES,
        lambda case: signature_run(case, construct),
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_sinch_sms_inbound_cases.json",
        REPOSITORY,
        GENERATOR,
        {
            **INBOUND_NOTES,
            "inbound": (
                "A case whose call is inbound runs parse_sinch_webhook(payload, channel_id) "
                "(parse) and extract_sinch_meta(payload) (meta) on the same payload; one "
                "whose call is extract_sms_meta runs extract_sms_meta(provider, payload), "
                "provider as the request names it."
            ),
        },
        sinch_sms_inbound_cases.CASES,
        lambda case: inbound_run(case, read),
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )


if __name__ == "__main__":
    main()
