#!/usr/bin/env python3
"""Write what RoomKit's Python Telnyx RCS provider sends, verifies and reads,
case by case, in three fixtures.

- ``python_telnyx_rcs_cases.json``: each case builds ``TelnyxRCSProvider`` and
  runs its ``send`` or its ``check_capability`` once against a fake of
  Telnyx's API (``httpx2.MockTransport`` in place of the transport of the
  client the provider makes: nothing leaves this script), and records the
  configuration, the request, each HTTP request and the answer the fake gave
  it, and what Python gave: its ``RCSDeliveryResult``, its boolean, or the
  error it raised, and the measures it wrote on the telemetry a channel hands
  it (``telnyx_rcs_cases.py``).
- ``python_telnyx_rcs_signature_cases.json``: what ``verify_signature``
  decides of a webhook's body, signature and timestamp: every case of the SMS
  provider's check (``telnyx_sms_signature_cases.py``), the RCS provider
  built of the same key and public key, its clock stopped at
  ``wire_capture.NOW``.
- ``python_telnyx_rcs_inbound_cases.json``: what ``parse_telnyx_rcs_webhook``
  makes of a webhook's JSON, strict and not (``telnyx_rcs_inbound_cases.py``).

Run it in the environment its ``PINS_FILE`` pins,
``scripts/messaging_capture_requirements.txt``. Each fixture records the
versions and the commit of ``roomkit`` it was written from.
"""

from __future__ import annotations

import asyncio
from dataclasses import replace
from pathlib import Path
from typing import Any

import httpx2
import nacl
import roomkit.providers.telnyx._signature as telnyx_signature
import telnyx_rcs_inbound_cases
import telnyx_sms_signature_cases
from capture_pins import pins_header
from generate_telnyx_sms_cases import TELNYX_SIGNATURE_NOTES
from rcs_capture import INBOUND_NOTES, send_notes, send_run
from roomkit.providers.telnyx import TelnyxRCSConfig, TelnyxRCSProvider
from roomkit.providers.telnyx.rcs import parse_telnyx_rcs_webhook
from sms_capture import given, inbound_run, message_form, signature_run, write_fixture
from telnyx_rcs_cases import AGENT, CASES
from wire_capture import Case, Clock, prepare

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
FIXTURES = REPOSITORY / "crates/roomkit-providers-telnyx/tests/fixtures"
GENERATOR = "scripts/generate_telnyx_rcs_cases.py"

SEND_NOTES = send_notes("TelnyxRCSConfig", "TELNYX_", "the JSON body as an object")

SIGNATURE_NOTES = {
    **TELNYX_SIGNATURE_NOTES,
    "config": (
        "The keyword arguments of TelnyxRCSConfig, the API key of the SMS provider's cases "
        "with an RCS agent, and public_key, the provider's keyword argument (null for none)."
    ),
}


def construct(config: dict[str, Any]) -> TelnyxRCSProvider:
    return TelnyxRCSProvider(TelnyxRCSConfig(**config))


def construct_verifying(config: dict[str, Any]) -> TelnyxRCSProvider:
    settings = {name: value for name, value in config.items() if name != "public_key"}
    return TelnyxRCSProvider(TelnyxRCSConfig(**settings), public_key=config["public_key"])


def send(case: Case) -> dict[str, Any]:
    return asyncio.run(send_run(case, construct))


def rcs_account(sms: Case) -> Case:
    """``sms``, a case of the SMS provider's check, its configuration the
    RCS provider's of the same key and public key."""
    account = {"api_key": sms.config["api_key"], "public_key": sms.config["public_key"]}
    return replace(sms, config={**account, "agent_id": AGENT})


def read(request: dict[str, Any]) -> dict[str, Any]:
    """What the parser, strict and not, makes of an inbound request."""
    payload, channel = request["payload"], request["channel_id"]
    return {
        "parse": given(lambda: parse_telnyx_rcs_webhook(payload, channel), message_form),
        "parse_not_strict": given(
            lambda: parse_telnyx_rcs_webhook(payload, channel, strict=False), message_form
        ),
    }


def main() -> None:
    pinned = pins_header(PINS_FILE)
    prepare(httpx2, "TELNYX_")
    telnyx_signature.time = Clock()  # type: ignore[assignment]
    write_fixture(
        FIXTURES / "python_telnyx_rcs_cases.json",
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
        FIXTURES / "python_telnyx_rcs_signature_cases.json",
        REPOSITORY,
        GENERATOR,
        SIGNATURE_NOTES,
        [rcs_account(found) for found in telnyx_sms_signature_cases.CASES],
        lambda case: signature_run(case, construct_verifying),
        sdk=nacl,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_telnyx_rcs_inbound_cases.json",
        REPOSITORY,
        GENERATOR,
        {
            **INBOUND_NOTES,
            "inbound": (
                "Each case runs parse_telnyx_rcs_webhook(payload, channel_id) (parse) and "
                "parse_telnyx_rcs_webhook(payload, channel_id, strict=False) "
                "(parse_not_strict) on the same payload."
            ),
        },
        telnyx_rcs_inbound_cases.CASES,
        lambda case: inbound_run(case, read),
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )


if __name__ == "__main__":
    main()
