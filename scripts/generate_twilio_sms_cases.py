#!/usr/bin/env python3
"""Write what RoomKit's Python Twilio SMS provider sends, verifies and reads,
case by case, in three fixtures.

- ``python_twilio_sms_cases.json``: each case builds ``TwilioSMSProvider`` and
  runs its ``send`` once against a fake of Twilio's Messages API
  (``httpx2.MockTransport`` in place of the transport of the client the provider
  makes: nothing leaves this script), and records the configuration, the
  request, each HTTP request and the answer the fake gave it, and what Python
  gave: its ``ProviderResult`` or the error it raised, and the measures it
  wrote on the telemetry a channel hands it (``twilio_sms_cases.py``).
- ``python_twilio_sms_signature_cases.json``: what ``verify_signature``
  decides of a webhook's body, signature and URL
  (``twilio_sms_signature_cases.py``).
- ``python_twilio_sms_inbound_cases.json``: what ``parse_twilio_webhook``,
  ``extract_twilio_meta`` and ``extract_sms_meta`` make of a webhook's form,
  and what the meta read converts to (``twilio_sms_inbound_cases.py``).

Run it in the environment its ``PINS_FILE`` pins,
``scripts/messaging_capture_requirements.txt``. Each fixture records the
versions and the commit of ``roomkit`` it was written from.
"""

from __future__ import annotations

import asyncio
from pathlib import Path
from typing import Any

import httpx2
import twilio_sms_inbound_cases
import twilio_sms_signature_cases
from capture_pins import pins_header
from roomkit.providers.sms.meta import extract_sms_meta, extract_twilio_meta
from roomkit.providers.twilio import TwilioConfig, TwilioSMSProvider, parse_twilio_webhook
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
from twilio_sms_cases import CASES
from wire_capture import Case, prepare

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
FIXTURES = REPOSITORY / "crates/roomkit-providers-twilio/tests/fixtures"
GENERATOR = "scripts/generate_twilio_sms_cases.py"

SEND_NOTES = send_notes(
    "TwilioConfig",
    "TWILIO_",
    "the body as the pairs of its form in the order sent, an empty value kept",
)

TWILIO_SIGNATURE_NOTES = {
    "config": (
        "The keyword arguments of TwilioConfig. The auth token, the key of the signature, "
        "is a placeholder."
    ),
    **SIGNATURE_NOTES,
    "request.url": "The URL verify_signature is told Twilio called, null for none.",
    "signature": (
        "Each signature was computed by the cases' script as Twilio computes one: the URL, "
        "then every parameter sorted by name, each distinct value of a name sorted, written "
        "as name then value; HMAC-SHA1 keyed by the token, in base64. Cases named so sign "
        "otherwise, with another token, or another URL."
    ),
}


def construct(config: dict[str, Any]) -> TwilioSMSProvider:
    return TwilioSMSProvider(TwilioConfig(**config))


def send(case: Case) -> dict[str, Any]:
    return asyncio.run(send_run(case, construct))


def signature(case: Case) -> dict[str, Any]:
    return signature_run(case, construct)


def read(request: dict[str, Any]) -> dict[str, Any]:
    """What the parser and the reader make of an inbound request; for an
    ``extract_sms_meta`` case, what the reader of the name given makes."""
    payload, channel = request["payload"], request["channel_id"]
    if "provider" in request:
        return {"meta": read_meta(lambda: extract_sms_meta(request["provider"], payload), channel)}
    return {
        "parse": given(lambda: parse_twilio_webhook(payload, channel), message_form),
        "meta": read_meta(lambda: extract_twilio_meta(payload), channel),
    }


def main() -> None:
    pinned = pins_header(PINS_FILE)
    prepare(httpx2, "TWILIO_")
    write_fixture(
        FIXTURES / "python_twilio_sms_cases.json",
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
        FIXTURES / "python_twilio_sms_signature_cases.json",
        REPOSITORY,
        GENERATOR,
        TWILIO_SIGNATURE_NOTES,
        twilio_sms_signature_cases.CASES,
        signature,
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_twilio_sms_inbound_cases.json",
        REPOSITORY,
        GENERATOR,
        {
            **INBOUND_NOTES,
            "inbound": (
                "A case whose call is inbound runs parse_twilio_webhook(payload, channel_id) "
                "(parse) and extract_twilio_meta(payload) (meta) on the same payload; one "
                "whose call is extract_sms_meta runs extract_sms_meta(provider, payload), "
                "provider as the request names it."
            ),
        },
        twilio_sms_inbound_cases.CASES,
        lambda case: inbound_run(case, read),
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )


if __name__ == "__main__":
    main()
