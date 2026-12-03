"""The recorded SMS cases replayed through the package's SMS providers.

Each case of ``python_<vendor>_sms_cases.json``, captured on RoomKit's own
SMS provider of the vendor, is asked of the package's provider as RoomKit's
``SMSChannel`` asks it, against a local fake of the endpoint: the requests
sent, the result or the error given and the measures written are Python's,
as the Rust replay finds them. Each case of
``python_<vendor>_sms_signature_cases.json`` is asked of its
``verify_signature``, and each of ``python_<vendor>_sms_inbound_cases.json``
of its webhook readers, ``extract_sms_meta`` and the steps of a split MMS
included: the same decision, the same message and the same
``WebhookMeta``.

Every case given otherwise is named, with the start of each difference: as
the Rust replay names it, but for what runs as Python here. A reader of the
package gives RoomKit's own ``WebhookMeta``, whose conversions are
Python's, and ``extract_sms_meta`` is the package's (HITL 88749f1a).
"""

from __future__ import annotations

import asyncio
import copy
import unittest
from typing import Any

from email_replay import _event
from fake_endpoint import Fake
from replay_cases import reply_of
from roomkit.providers.sinch import SinchConfig as RoomKitSinchConfig
from roomkit.providers.telnyx import TelnyxConfig as RoomKitTelnyxConfig
from roomkit.providers.twilio import TwilioConfig as RoomKitTwilioConfig
from roomkit.providers.voicemeup import VoiceMeUpConfig as RoomKitVoiceMeUpConfig
from roomkit_providers.sms import sinch, telnyx, twilio, voicemeup
from sms_replay import (
    SmsReplays,
    differ,
    differences_of_a_send,
    every_case,
    every_send,
    received,
    replay_send,
    verified,
)

# A send the Rust replays name, for the same reasons: the client's words of
# a connection that failed, the key a refusal repeats handed on without it,
# and an answer of success Python's own reader raises on.
TRANSPORT_AND_KEY = {
    "refused": ["the result"],
    "lost_midway": ["the result"],
    "a_refusal_that_repeats_the_key": ["the result"],
    "an_error_that_repeats_the_key": ["the result"],
}


def reader(*names: str) -> dict[str, list[str]]:
    """The send cases whose answer Python's own reader raises on, which the
    provider fails in its own words."""
    return {name: ["a "] for name in names}


# A field of the meta that holds no text where RoomKit's Rust meta holds one.
NO_TEXT = ["meta: a failure where Python answers"]
# A time of no zone, or of an offset, held in UTC (HITL c0678069, RMK-2286).
UTC = ["meta.fields.timestamp is ", "meta.to_inbound.message.metadata.timestamp is "]
# A signature check safe where Python's leaves a way open (HITL 8ab11c41).
SAFE = ["result is false"]

TWILIO = SmsReplays(
    vendor="twilio",
    provider=twilio.TwilioSMS,
    config=twilio.TwilioConfig,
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
    webhooks={
        "a_body_that_is_null": NO_TEXT,
        "a_sender_that_is_null": NO_TEXT,
        "a_message_sid_that_is_a_number": NO_TEXT,
    },
)
SINCH = SmsReplays(
    vendor="sinch",
    provider=sinch.SinchSMS,
    config=sinch.SinchConfig,
    module=sinch,
    sends={
        **TRANSPORT_AND_KEY,
        **reader("an_id_that_is_no_text", "an_answer_that_is_a_list", "an_answer_that_is_no_json"),
    },
    webhooks={
        # A + before ASCII digits alone, the MSISDN Sinch writes.
        "a_sender_of_arabic_indic_digits": ["parse.message.sender_id is "],
        "a_sender_of_superscript_digits": ["parse.message.sender_id is "],
        "a_time_without_a_zone": UTC,
        "a_time_with_an_offset": UTC,
        "a_sender_that_is_a_number": NO_TEXT,
        "a_body_that_is_null": NO_TEXT,
        "a_body_that_is_an_object": NO_TEXT,
        "an_id_that_is_a_number": NO_TEXT,
    },
)
TELNYX = SmsReplays(
    vendor="telnyx",
    provider=telnyx.TelnyxSMS,
    config=telnyx.TelnyxConfig,
    module=telnyx,
    sends={
        **TRANSPORT_AND_KEY,
        **reader(
            "an_id_that_is_no_text",
            "data_that_is_null",
            "data_that_is_a_list",
            "an_answer_that_is_a_list",
            "an_answer_that_is_no_json",
        ),
    },
    signatures={
        "a_timestamp_and_spaces": SAFE,
        "a_timestamp_and_a_plus_sign": SAFE,
        "a_timestamp_and_underscores": SAFE,
        "a_timestamp_of_arabic_indic_digits": SAFE,
        "a_signature_and_characters_outside_base64": SAFE,
    },
    webhooks={
        "a_time_without_a_zone": UTC,
        "a_text_that_is_null": NO_TEXT,
        "an_outbound_event_type_that_is_a_list": NO_TEXT,
    },
    clock=1767225600.0,
)
VOICEMEUP_TIMES = [
    "a_text_message",
    "an_empty_message",
    "no_message",
    "no_hash",
    "no_sender",
    "a_sender_in_e164",
    "no_direction",
    "an_outbound_message",
    "a_picture",
    "a_picture_and_its_text",
    "the_legacy_attachment_fields",
    "both_attachment_fields",
    "a_picture_without_its_type",
    "an_empty_attachment",
    "a_wrapper",
    "a_wrapper_in_capitals",
    "a_time_with_an_offset",
    "the_provider_s_name",
    "the_provider_s_name_capitalized",
    "the_provider_s_name_in_capitals",
]
VOICEMEUP = SmsReplays(
    vendor="voicemeup",
    provider=voicemeup.VoiceMeUpSMS,
    config=voicemeup.VoiceMeUpConfig,
    module=voicemeup,
    sends={
        **TRANSPORT_AND_KEY,
        **reader(
            "spaces_alone_over_1000_characters",
            "a_second_part_answered_with_no_json",
            "a_hash_that_is_no_text",
            "an_error_code_that_is_no_text",
            "details_that_are_null",
            "messages_that_are_no_objects",
            "an_answer_that_is_a_list",
            "an_answer_that_is_no_json",
        ),
    },
    webhooks={
        **dict.fromkeys(VOICEMEUP_TIMES, UTC),
        "a_message_that_is_null": NO_TEXT,
        "a_sender_that_is_a_number": NO_TEXT,
        "a_hash_that_is_a_number": NO_TEXT,
    },
)


class SplitMmsLinesAreRoomKitS(unittest.IsolatedAsyncioTestCase):
    """The lines RoomKit's VoiceMeUp provider logs of a split MMS: of the
    fixture's first part and its picture, of one sender at one time."""

    KEY = "14188050723:14184805945:2026-01-28 14:00:00"

    def setUp(self) -> None:
        cases = VOICEMEUP.fixture("inbound")["cases"]
        case = next(case for case in cases if case["name"] == "a_split_mms")
        self.first, self.picture = (step["parse"] for step in case["request"]["steps"][:2])
        self.provider = voicemeup.VoiceMeUpSMS(VOICEMEUP.config(**case["config"]))

    @staticmethod
    async def timers_ran() -> set[asyncio.Task[Any]]:
        """The timers of the first parts kept, once each ran."""
        timers = asyncio.all_tasks() - {asyncio.current_task()}
        await asyncio.wait(timers)
        return timers

    # Each line RoomKit's provider logs, on its logger, at its level, in its
    # words: a first part kept, then joined with its picture; kept, then
    # handed to the callback once its time passed; kept, then dropped with
    # no callback, its sender written as the webhook has it, None where it
    # has none.
    async def test_each_line_is_roomkit_s(self) -> None:
        handed: list[Any] = []
        unsent = {name: value for name, value in self.first.items() if name != "source_number"}
        unsent_key = self.KEY.removeprefix("14188050723")
        dropped = (
            "VoiceMeUp MMS timeout: discarding orphaned text from {} "
            "(set on_timeout via configure_mms to handle this)"
        )
        merged = f"VoiceMeUp MMS: merged text + media for {self.KEY}"
        invoked = f"VoiceMeUp MMS timeout: invoking callback for {self.KEY}"
        cases = [
            ("joined", self.first, self.KEY, merged),
            ("handed", self.first, self.KEY, invoked),
            ("dropped", self.first, self.KEY, dropped.format("14188050723")),
            ("dropped, no sender", unsent, unsent_key, dropped.format("None")),
        ]
        for name, first, key, then in cases:
            on_timeout = None if name.startswith("dropped") else handed.append
            self.provider.configure_mms(timeout_seconds=0.0, on_timeout=on_timeout)
            with (
                self.subTest(name),
                self.assertLogs("roomkit.providers.voicemeup.sms", "DEBUG") as logged,
            ):
                self.provider.parse_inbound(first, "sms-main")
                if name == "joined":
                    self.provider.parse_inbound(self.picture, "sms-main")
                await self.timers_ran()
                lines = [(record.levelname, record.getMessage()) for record in logged.records]
                level = "WARNING" if on_timeout is None else "DEBUG"
                kept = f"VoiceMeUp MMS: buffered first part for {key}"
                self.assertEqual(lines, [("DEBUG", kept), (level, then)])

    # What the callback raises is logged as RoomKit's logger of a task
    # logs it.
    async def test_what_the_callback_raises_is_logged_as_roomkit_logs_it(self) -> None:
        def fails(message: Any) -> None:
            raise ValueError("the callback failed")

        self.provider.configure_mms(timeout_seconds=0.0, on_timeout=fails)
        with self.assertLogs("roomkit.tasks", "ERROR") as logged:
            self.provider.parse_inbound(self.first, "sms-main")
            [timer] = await self.timers_ran()
        lines = [(record.levelname, record.getMessage()) for record in logged.records]
        said = f"Unhandled exception in task {timer.get_name()}: the callback failed"
        self.assertEqual(lines, [("ERROR", said)])


class EverySendReplaysAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_twilio(self) -> None:
        counts, wrong = await every_send(TWILIO)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 66, "named": 7})

    async def test_sinch(self) -> None:
        counts, wrong = await every_send(SINCH)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 56, "named": 6})

    async def test_telnyx(self) -> None:
        counts, wrong = await every_send(TELNYX)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 54, "named": 8})

    async def test_voicemeup(self) -> None:
        counts, wrong = await every_send(VOICEMEUP)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 65, "named": 11})


class EverySignatureIsDecidedAsPython(unittest.TestCase):
    def test_each_vendor(self) -> None:
        for replays, expected in (
            (TWILIO, {"as Python": 29, "named": 2}),
            (SINCH, {"as Python": 16}),
            (TELNYX, {"as Python": 35, "named": 5}),
            (VOICEMEUP, {"as Python": 2}),
        ):
            with self.subTest(vendor=replays.vendor):
                counts, wrong = every_case(replays, "signature", verified, replays.signatures)
                self.assertEqual(wrong, [])
                self.assertEqual(counts, expected)


class EveryWebhookIsReadAsPython(unittest.TestCase):
    def test_each_vendor(self) -> None:
        for replays, expected in (
            (TWILIO, {"as Python": 31, "named": 3}),
            (SINCH, {"as Python": 28, "named": 8}),
            (TELNYX, {"as Python": 39, "named": 3}),
            (VOICEMEUP, {"as Python": 23, "named": 23}),
        ):
            with self.subTest(vendor=replays.vendor):
                counts, wrong = every_case(replays, "inbound", received, replays.webhooks)
                self.assertEqual(wrong, [])
                self.assertEqual(counts, expected)


def found_once_wrong(replays: SmsReplays, kind: str, name: str, wrong: Any) -> list[str]:
    """What the comparison says of the case `name` once `wrong` changed what
    the package gave: the case must first replay as Python."""
    case = next(case for case in replays.fixture(kind)["cases"] if case["name"] == name)
    read = verified if kind == "signature" else received
    gave = read(replays, copy.deepcopy(case))
    found: list[str] = []
    differ("", case["expected"], gave, found)
    if found:
        raise AssertionError(f"{name} does not replay as Python: {found}")
    wrong(gave)
    differ("", case["expected"], gave, found)
    return found


class TheReplayComparesWhatItSays(unittest.TestCase):
    """Each wrong made in what was replayed is found."""

    def test_a_decision_otherwise(self) -> None:
        def flipped(gave: dict[str, Any]) -> None:
            gave["result"] = not gave["result"]

        found = found_once_wrong(SINCH, "signature", "a_valid_signature", flipped)
        self.assertTrue(any(said.startswith("result is") for said in found), found)

    def test_a_message_otherwise(self) -> None:
        def another(gave: dict[str, Any]) -> None:
            gave["parse"]["message"]["sender_id"] = "+15550000000"

        found = found_once_wrong(TWILIO, "inbound", "a_picture_and_its_text", another)
        self.assertTrue(any("parse.message.sender_id is" in said for said in found), found)

    def test_a_meta_otherwise(self) -> None:
        def another(gave: dict[str, Any]) -> None:
            gave["meta"]["fields"]["body"] = "other"

        found = found_once_wrong(TWILIO, "inbound", "a_picture_and_its_text", another)
        self.assertTrue(any("meta.fields.body is" in said for said in found), found)

    def test_a_step_less(self) -> None:
        def fewer(gave: dict[str, Any]) -> None:
            gave["steps"].pop()

        found = found_once_wrong(VOICEMEUP, "inbound", "a_split_mms", fewer)
        self.assertTrue(any(said.startswith("steps is") for said in found), found)

    def test_a_failure_where_python_answers(self) -> None:
        def failing(gave: dict[str, Any]) -> None:
            gave["parse"] = {"error": {"package": "no"}}

        found = found_once_wrong(TWILIO, "inbound", "a_picture_and_its_text", failing)
        self.assertTrue(any("parse: a failure where Python answers" in s for s in found), found)


class TheSendReplayComparesWhatItSays(unittest.IsolatedAsyncioTestCase):
    async def test_a_measure_less(self) -> None:
        case = next(c for c in VOICEMEUP.fixture()["cases"] if c["name"] == "a_text_message")
        async with Fake() as fake:
            replayed = await replay_send(VOICEMEUP, copy.deepcopy(case), fake)
        self.assertEqual(differences_of_a_send(case, replayed), [])
        replayed.measures.pop()
        found = differences_of_a_send(case, replayed)
        self.assertTrue(any(said.startswith("the measures") for said in found), found)


class EitherConfigurationTests(unittest.IsolatedAsyncioTestCase):
    # RoomKit's own configuration of the vendor builds the provider: it
    # sends what the package's configuration sends, to the endpoint read
    # the same way, and gives the same result.
    async def test_roomkit_s_configuration_sends_as_the_package_s(self) -> None:
        for replays, roomkit in (
            (TWILIO, RoomKitTwilioConfig),
            (SINCH, RoomKitSinchConfig),
            (TELNYX, RoomKitTelnyxConfig),
            (VOICEMEUP, RoomKitVoiceMeUpConfig),
        ):
            case = next(c for c in replays.fixture()["cases"] if c["name"] == "a_text_message")
            asked = case["request"]
            sent = []
            for config in (replays.config, roomkit):
                async with Fake() as fake:
                    members = {**case["config"], "api_base_url": f"http://127.0.0.1:{fake.port}/"}
                    provider = replays.provider(config(**members))
                    fake.answer(*(reply_of(exchange["response"]) for exchange in case["exchanges"]))
                    event = _event(asked["content"])
                    result = await provider.send(event, asked["to"], from_=asked["from_"])
                    await provider.close()
                    await fake.served()
                    seen = [(seen.method, seen.target, seen.body) for seen in fake.seen]
                    sent.append((result.model_dump(exclude={"timestamp"}), seen))
            with self.subTest(vendor=replays.vendor):
                self.assertEqual(sent[0], sent[1])
                self.assertEqual(len(sent[1][1]), 1)
                self.assertTrue(sent[1][0]["success"])


if __name__ == "__main__":
    unittest.main()
