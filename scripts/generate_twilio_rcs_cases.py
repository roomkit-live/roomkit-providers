#!/usr/bin/env python3
"""Write what RoomKit's Python Twilio RCS provider sends, verifies and reads,
case by case, in three fixtures.

- ``python_twilio_rcs_cases.json``: each case builds ``TwilioRCSProvider`` and
  runs its ``send`` once against a fake of Twilio's Messages API
  (``httpx2.MockTransport`` in place of the transport of the client the provider
  makes: nothing leaves this script), and records the configuration, the
  request, each HTTP request and the answer the fake gave it, and what Python
  gave: its ``RCSDeliveryResult`` or the error it raised, and the measures it
  wrote on the telemetry a channel hands it (``twilio_rcs_cases.py``).
- ``python_twilio_rcs_signature_cases.json``: what ``verify_signature``
  decides of a webhook's body, signature and URL: every case of the SMS
  provider's check (``twilio_sms_signature_cases.py``), the RCS provider
  built of the same account.
- ``python_twilio_rcs_inbound_cases.json``: what ``parse_twilio_rcs_webhook``
  makes of a webhook's form (``twilio_rcs_inbound_cases.py``).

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
import twilio_rcs_inbound_cases
import twilio_sms_signature_cases
from capture_pins import pins_header
from generate_twilio_sms_cases import TWILIO_SIGNATURE_NOTES
from rcs_capture import INBOUND_NOTES, send_notes, send_run
from roomkit.providers.twilio import TwilioRCSConfig, TwilioRCSProvider
from roomkit.providers.twilio.rcs import parse_twilio_rcs_webhook
from sms_capture import given, inbound_run, message_form, signature_run, write_fixture
from twilio_rcs_cases import CASES, SERVICE
from wire_capture import Case, prepare

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/messaging_capture_requirements.txt"
FIXTURES = REPOSITORY / "crates/roomkit-providers-twilio/tests/fixtures"
GENERATOR = "scripts/generate_twilio_rcs_cases.py"

SEND_NOTES = send_notes(
    "TwilioRCSConfig",
    "TWILIO_",
    "the body as the pairs of its form in the order sent, an empty value kept",
)

SIGNATURE_NOTES = {
    **TWILIO_SIGNATURE_NOTES,
    "config": (
        "The keyword arguments of TwilioRCSConfig: the account and auth token of the SMS "
        "provider's cases, with an RCS messaging service. The auth token, the key of the "
        "signature, is a placeholder."
    ),
}


def construct(config: dict[str, Any]) -> TwilioRCSProvider:
    return TwilioRCSProvider(TwilioRCSConfig(**config))


def send(case: Case) -> dict[str, Any]:
    return asyncio.run(send_run(case, construct))


def rcs_account(sms: Case) -> Case:
    """``sms``, a case of the SMS provider's check, its configuration the
    RCS provider's of the same account."""
    account = {name: sms.config[name] for name in ("account_sid", "auth_token")}
    return replace(sms, config={**account, "messaging_service_sid": SERVICE})


def signature(case: Case) -> dict[str, Any]:
    return signature_run(case, construct)


def read(request: dict[str, Any]) -> dict[str, Any]:
    """What the parser makes of an inbound request."""
    payload, channel = request["payload"], request["channel_id"]
    return {"parse": given(lambda: parse_twilio_rcs_webhook(payload, channel), message_form)}


def main() -> None:
    pinned = pins_header(PINS_FILE)
    prepare(httpx2, "TWILIO_")
    write_fixture(
        FIXTURES / "python_twilio_rcs_cases.json",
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
        FIXTURES / "python_twilio_rcs_signature_cases.json",
        REPOSITORY,
        GENERATOR,
        SIGNATURE_NOTES,
        [rcs_account(found) for found in twilio_sms_signature_cases.CASES],
        signature,
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )
    write_fixture(
        FIXTURES / "python_twilio_rcs_inbound_cases.json",
        REPOSITORY,
        GENERATOR,
        {
            **INBOUND_NOTES,
            "inbound": (
                "Each case runs parse_twilio_rcs_webhook(payload, channel_id) (parse); the "
                "payloads of the SMS provider's inbound cases come first, under their names."
            ),
        },
        twilio_rcs_inbound_cases.CASES,
        lambda case: inbound_run(case, read),
        sdk=httpx2,
        http=httpx2,
        pinned=pinned,
    )


if __name__ == "__main__":
    main()
