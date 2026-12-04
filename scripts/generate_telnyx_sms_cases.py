#!/usr/bin/env python3
"""Write what RoomKit's Python Telnyx SMS provider sends, verifies and reads,
case by case, in three fixtures.

- ``python_telnyx_sms_cases.json``: each case builds ``TelnyxSMSProvider`` and
  runs its ``send`` once against a fake of Telnyx's API (``httpx2.MockTransport``
  in place of the transport of the client the provider makes: nothing leaves
  this script), and records the configuration, the request, each HTTP request
  and the answer the fake gave it, and what Python gave: its
  ``ProviderResult`` or the error it raised, and the measures it wrote on the
  telemetry a channel hands it (``telnyx_sms_cases.py``).
- ``python_telnyx_sms_signature_cases.json``: what ``verify_signature``
  decides of a webhook's body, signature and timestamp, the clock stopped
  (``telnyx_sms_signature_cases.py``).
- ``python_telnyx_sms_inbound_cases.json``: what ``parse_telnyx_webhook``,
  strict and not, ``extract_telnyx_meta`` and ``extract_sms_meta`` make of a
  webhook's body, and what the meta read converts to
  (``telnyx_sms_inbound_cases.py``).

Run it in the environment its ``PINS_FILE`` pins,
``scripts/messaging_capture_requirements.txt``. Each fixture records the
versions and the commit of ``roomkit`` it was written from.
"""

from __future__ import annotations

import asyncio
from pathlib import Path
from typing import Any

import httpx2
import nacl
import roomkit.providers.telnyx._signature as telnyx_signature
import telnyx_sms_inbound_cases
import telnyx_sms_signature_cases
from capture_pins import pins_header
from roomkit.providers.sms.meta import extract_sms_meta, extract_telnyx_meta
from roomkit.providers.telnyx import TelnyxConfig, TelnyxSMSProvider, parse_telnyx_webhook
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
from telnyx_sms_cases import CASES
from wire_capture import Case, Clock, prepare

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
FIXTURES = REPOSITORY / "crates/roomkit-providers-telnyx/tests/fixtures"
GENERATOR = "scripts/generate_telnyx_sms_cases.py"

SEND_NOTES = send_notes(
    "TelnyxConfig", "TELNYX_", "the body as JSON with its members in the order sent"
)

TELNYX_SIGNATURE_NOTES = {
    "config": (
        "The keyword arguments of TelnyxConfig, and public_key, the provider's own argument: "
        "the base64 Ed25519 public key it verifies with, null for none. The API key is a "
        "placeholder; the signing keys are made by the cases' script from fixed seeds."
    ),
    **SIGNATURE_NOTES,
    "clock": (
        "verify_signature reads the time, stopped at the fixture's clock (1767225600 seconds "
        "since 1970) for every case."
    ),
    "signature": (
        "Each signature was computed by the cases' script as Telnyx computes one: Ed25519 "
        "over the timestamp, '|' and the body, in base64. Cases named so sign with another "
        "key, another timestamp, or another body."
    ),
}


def construct(config: dict[str, Any]) -> TelnyxSMSProvider:
    return TelnyxSMSProvider(TelnyxConfig(**config))


def construct_verifying(config: dict[str, Any]) -> TelnyxSMSProvider:
    settings = {name: value for name, value in config.items() if name != "public_key"}
    return TelnyxSMSProvider(TelnyxConfig(**settings), public_key=config["public_key"])


def send(case: Case) -> dict[str, Any]:
    return asyncio.run(send_run(case, construct))


def read(request: dict[str, Any]) -> dict[str, Any]:
    """What the parser, strict and not, and the reader make of an inbound
    request; for an ``extract_sms_meta`` case, what the reader of the name
    given makes."""
    payload, channel = request["payload"], request["channel_id"]
    if "provider" in request:
        return {"meta": read_meta(lambda: extract_sms_meta(request["provider"], payload), channel)}
    return {
        "parse": given(lambda: parse_telnyx_webhook(payload, channel), message_form),
        "parse_not_strict": given(
            lambda: parse_telnyx_webhook(payload, channel, strict=False), message_form
        ),
        "meta": read_meta(lambda: extract_telnyx_meta(payload), channel),
    }


def main() -> None:
    pinned = pins_header(PINS_FILE)
    prepare(httpx2, "TELNYX_")
    telnyx_signature.time = Clock()  # type: ignore[assignment]
    write_fixture(
        FIXTURES / "python_telnyx_sms_cases.json",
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
        FIXTURES / "python_telnyx_sms_signature_cases.json",
        REPOSITORY,
        GENERATOR,
        TELNYX_SIGNATURE_NOTES,
        telnyx_sms_signature_cases.CASES,
        lambda case: signature_run(case, construct_verifying),
        sdk=nacl,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_telnyx_sms_inbound_cases.json",
        REPOSITORY,
        GENERATOR,
        {
            **INBOUND_NOTES,
            "inbound": (
                "A case whose call is inbound runs parse_telnyx_webhook(payload, channel_id) "
                "(parse), the same with strict=False (parse_not_strict), and "
                "extract_telnyx_meta(payload) (meta) on the same payload; one whose call is "
                "extract_sms_meta runs extract_sms_meta(provider, payload), provider as the "
                "request names it."
            ),
        },
        telnyx_sms_inbound_cases.CASES,
        lambda case: inbound_run(case, read),
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )


if __name__ == "__main__":
    main()
