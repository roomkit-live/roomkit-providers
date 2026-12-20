"""The recorded RCS cases replayed through the package's RCS providers.

Each case of ``python_<vendor>_rcs_cases.json``, captured on RoomKit's own
RCS provider of the vendor, is asked of the package's provider as RoomKit's
``RCSChannel`` asks a send, or as a host asks ``check_capability``, against
a local fake of the endpoint: the requests sent, the result or the error
given and the measures written are Python's, as the Rust replay finds them.
Each case of ``python_<vendor>_rcs_signature_cases.json`` is asked of its
``verify_signature``, and each of ``python_<vendor>_rcs_inbound_cases.json``
of its webhook reader: the same decision and the same message.

Every case given otherwise is named, with the start of each difference, as
the Rust replay names it.
"""

from __future__ import annotations

import copy
import unittest
from typing import Any

from rcs_replay import RcsReplays, every_call, received
from roomkit.providers.telnyx import TelnyxRCSConfig as RoomKitTelnyxRCSConfig
from roomkit.providers.twilio import TwilioRCSConfig as RoomKitTwilioRCSConfig
from roomkit_providers.rcs import telnyx, twilio
from sms_replay import differ, every_case, verified

# A call the Rust replays name, for the same reason as the SMS providers':
# the key a refusal repeats handed on without it.
TRANSPORT_AND_KEY = {
    "a_refusal_that_repeats_the_key": ["the result"],
}


def reader(*names: str) -> dict[str, list[str]]:
    """The cases whose answer Python's own reader raises on, which the
    provider fails in its own words."""
    return {name: ["a "] for name in names}


# A signature check safe where Python's leaves a way open (HITL 8ab11c41).
SAFE = ["result is false"]

TWILIO = RcsReplays(
    vendor="twilio",
    provider=twilio.TwilioRCS,
    config=twilio.TwilioRCSConfig,
    module=twilio,
    sends={
        **TRANSPORT_AND_KEY,
        **reader(
            "a_sid_that_is_no_text",
            "an_answer_that_is_a_list",
            "an_answer_that_is_no_json",
            "an_empty_answer",
        ),
    },
    signatures={
        "a_json_body_and_the_signature_of_its_url": SAFE,
        "another_json_body_and_the_same_signature": SAFE,
    },
)
TELNYX = RcsReplays(
    vendor="telnyx",
    provider=telnyx.TelnyxRCS,
    config=telnyx.TelnyxRCSConfig,
    module=telnyx,
    sends={
        **TRANSPORT_AND_KEY,
        **reader(
            "an_id_that_is_no_text",
            "data_that_is_null",
            "data_that_is_a_list",
            "an_answer_that_is_a_list",
            "an_answer_that_is_no_json",
            "capabilities_that_are_null",
            "a_capability_answer_that_is_a_list",
            "a_capability_answer_that_is_no_json",
        ),
    },
    signatures={
        "a_timestamp_and_spaces": SAFE,
        "a_timestamp_and_a_plus_sign": SAFE,
        "a_timestamp_and_underscores": SAFE,
        "a_timestamp_of_arabic_indic_digits": SAFE,
        "a_signature_and_characters_outside_base64": SAFE,
    },
    clock=1767225600.0,
)


class EveryCallReplaysAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_twilio(self) -> None:
        counts, wrong = await every_call(TWILIO)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 73, "named": 5})

    async def test_telnyx(self) -> None:
        counts, wrong = await every_call(TELNYX)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 91, "named": 9})


class EverySignatureIsDecidedAsPython(unittest.TestCase):
    def test_each_vendor(self) -> None:
        for replays, expected in (
            (TWILIO, {"as Python": 29, "named": 2}),
            (TELNYX, {"as Python": 35, "named": 5}),
        ):
            with self.subTest(vendor=replays.vendor):
                counts, wrong = every_case(replays, "signature", verified, replays.signatures)
                self.assertEqual(wrong, [])
                self.assertEqual(counts, expected)


class EveryWebhookIsReadAsPython(unittest.TestCase):
    def test_each_vendor(self) -> None:
        for replays, expected in (
            (TWILIO, {"as Python": 33}),
            (TELNYX, {"as Python": 37}),
        ):
            with self.subTest(vendor=replays.vendor):
                counts, wrong = every_case(replays, "inbound", received, replays.webhooks)
                self.assertEqual(wrong, [])
                self.assertEqual(counts, expected)


class TheReplayComparesWhatItSays(unittest.TestCase):
    """Each wrong made in what was replayed is found."""

    def test_a_message_otherwise(self) -> None:
        case = next(
            case
            for case in TELNYX.fixture("inbound")["cases"]
            if case["name"] == "a_picture_and_a_file"
        )
        gave = received(TELNYX, copy.deepcopy(case))
        found: list[str] = []
        differ("", case["expected"], gave, found)
        self.assertEqual(found, [])
        gave["parse_not_strict"]["message"]["metadata"]["agent_id"] = "another"
        differ("", case["expected"], gave, found)
        self.assertTrue(any("metadata.agent_id is" in said for said in found), found)


class EitherConfigurationTests(unittest.IsolatedAsyncioTestCase):
    # RoomKit's own configuration builds the same provider as the package's,
    # for a host that moves from RoomKit's provider.
    async def test_roomkit_s_configuration_builds_the_provider(self) -> None:
        given: list[tuple[Any, Any]] = [
            (
                twilio.TwilioRCS,
                RoomKitTwilioRCSConfig(
                    account_sid="AC1",
                    auth_token="placeholder-not-a-key",
                    messaging_service_sid="MG1",
                ),
            ),
            (
                telnyx.TelnyxRCS,
                RoomKitTelnyxRCSConfig(api_key="placeholder-not-a-key", agent_id="agent"),
            ),
        ]
        for provider, config in given:
            with self.subTest(provider=provider.__name__):
                built = provider(config)
                self.assertTrue(built.name.endswith("RCSProvider"))
                self.assertIn(built.sender_id, ("MG1", "agent"))
                self.assertTrue(built.supports_fallback)
                await built.close()

    # Twilio checks no number's capability, as RoomKit's provider.
    async def test_twilio_checks_no_number(self) -> None:
        config = twilio.TwilioRCSConfig(
            account_sid="AC1", auth_token="placeholder-not-a-key", messaging_service_sid="MG1"
        )
        provider = twilio.TwilioRCS(config)
        with self.assertRaises(NotImplementedError) as raised:
            await provider.check_capability("+15145559999")
        self.assertEqual(
            str(raised.exception), "TwilioRCSProvider does not support RCS capability checking"
        )
        await provider.close()


class RawPayloadTests(unittest.TestCase):
    def test_audit_fields_keep_integer_precision_and_do_not_alias_the_input(self) -> None:
        sequence = 123456789012345678901
        for vendor, parse, payload in (
            (
                "twilio",
                twilio.parse_twilio_rcs_webhook,
                {"From": "+1555", "Body": "hi", "MessageSid": "SM1"},
            ),
            (
                "telnyx",
                telnyx.parse_telnyx_rcs_webhook,
                {
                    "data": {
                        "event_type": "message.received",
                        "payload": {
                            "id": "m1",
                            "direction": "inbound",
                            "from": {"phone_number": "+1555"},
                            "text": "hi",
                        },
                    }
                },
            ),
        ):
            with self.subTest(vendor=vendor):
                extra = {"sequence": sequence}
                given = {**payload, "extra": extra}
                message = parse(given, "rcs")
                self.assertEqual(message.raw_payload, given)
                extra["sequence"] = 0
                self.assertEqual(message.raw_payload["extra"]["sequence"], sequence)


if __name__ == "__main__":
    unittest.main()
