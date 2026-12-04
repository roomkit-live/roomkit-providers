"""The send cases ``generate_telnyx_sms_cases.py`` runs on RoomKit's Python
Telnyx SMS provider: what it sends of a message to Telnyx's API
(``POST /v2/messages``, JSON, the API key as a bearer: the sender, the
recipient, the text, the media URLs, the messaging profile), what it reads of
the answer (``data.id``), what it refuses before any request, and the result
it gives for a refusal or a failure of the transport.

A request is written as ``twilio_sms_cases`` writes one.
"""

from __future__ import annotations

import json
from typing import Any

from sms_capture import (
    FROM,
    NOTHING_TO_SEND,
    composite,
    media,
    message,
    picture,
    pictures,
    rich,
    text,
)
from wire_capture import (
    KEY,
    LOST,
    REFUSED,
    RESET,
    SMS_SEND,
    TIMED_OUT,
    TIMEOUT,
    Case,
    Reply,
    annotate,
    answer,
    half,
    page,
    registrar,
)

CASES: list[Case] = []
case = registrar(CASES)

CONFIG = {"api_key": KEY, "from_number": FROM}
PROFILE = {**CONFIG, "messaging_profile_id": "40017a2e-1111-2222-3333-444455556666"}
MESSAGE_ID = "40385f64-5717-4562-b3fc-2c963f66afa6"


def sent_ok(message_id: Any = MESSAGE_ID, status: int = 200) -> Reply:
    """Telnyx's answer to a message it takes: the message, under ``data``."""
    data = {"id": message_id, "record_type": "message", "direction": "outbound", "type": "SMS"}
    return answer({"data": data}, status)


def refused(status: int, body: Any) -> Reply:
    """A refusal whose body is JSON, as its text."""
    return Reply(status=status, headers={"content-type": "application/json"}, text=json.dumps(body))


def errors(*found: dict[str, Any]) -> dict[str, Any]:
    return {"errors": list(found)}


def telnyx_error(code: Any = "40310", detail: Any = "The 'to' address should be +E.164.") -> dict:
    return {"code": code, "title": "Invalid 'to' address", "detail": detail}


SENT = "send answer"

# -- A message -----------------------------------------------------------------------

case("a_text_message", SENT, SMS_SEND, CONFIG, message(), sent_ok())
case("a_sender_of_the_call", SENT, SMS_SEND, CONFIG, message(from_="+15145550000"), sent_ok())
case("an_empty_sender_of_the_call", SENT, SMS_SEND, CONFIG, message(from_=""), sent_ok())
case("a_messaging_profile", SENT, SMS_SEND, PROFILE, message(), sent_ok())
case(
    "a_messaging_profile_and_a_sender_of_the_call",
    SENT,
    SMS_SEND,
    PROFILE,
    message(from_="+15145550000"),
    sent_ok(),
)
case(
    "an_empty_messaging_profile",
    SENT,
    SMS_SEND,
    {**CONFIG, "messaging_profile_id": ""},
    message(),
    sent_ok(),
)
case("a_recipient_not_in_e164", SENT, SMS_SEND, CONFIG, message(to="514 555-9999"), sent_ok())
case(
    "text_beyond_ascii",
    SENT,
    SMS_SEND,
    CONFIG,
    message(text("Votre commande est partie ✓ 📦\nÀ bientôt.")),
    sent_ok(),
)
case("a_long_text", SENT, SMS_SEND, CONFIG, message(text("x" * 2000)), sent_ok())

BODY = "send body"

# What Telnyx takes of a text (RMK-2396): 1530 GSM-7 septets, a character of
# the extension table taking two; 670 UTF-16 units once a character is
# outside GSM-7, but a cut to 670 that keeps GSM-7 alone is cut to 1530
# septets instead.
EMOJI = "\N{GRINNING FACE}"
E_CIRCUMFLEX = "\N{LATIN SMALL LETTER E WITH CIRCUMFLEX}"
EXTENSION = "\N{EURO SIGN}" * 400
for name, body in [
    ("a_text_of_1530_septets", "x" * 1530),
    ("a_text_of_1531_septets", "x" * 1531),
    ("a_text_outside_gsm7_of_670_units", EMOJI + "x" * 668),
    ("a_text_outside_gsm7_of_671_units", EMOJI + "x" * 669),
    ("extension_characters_of_1530_septets", EXTENSION + "[" * 365),
    ("extension_characters_of_1532_septets", EXTENSION + "[" * 366),
    ("a_text_cut_in_gsm7_before_a_character_outside_it", "x" * 1000 + E_CIRCUMFLEX),
]:
    case(name, BODY, SMS_SEND, CONFIG, message(text(body)), sent_ok())
case("a_rich_message", BODY, SMS_SEND, CONFIG, message(rich("<p>Hi</p>", format="html")), sent_ok())
case(
    "a_system_message",
    BODY,
    SMS_SEND,
    CONFIG,
    message({"type": "system", "body": "The room was closed."}),
    sent_ok(),
)
case(
    "a_composite_of_texts",
    BODY,
    SMS_SEND,
    CONFIG,
    message(composite(text("Hello"), text("there"))),
    sent_ok(),
)
for name, content in NOTHING_TO_SEND.items():
    case(name, "refused body", SMS_SEND, CONFIG, message(content))

# -- Media -----------------------------------------------------------------------------

MEDIA = "send media"
case("a_picture", MEDIA, SMS_SEND, CONFIG, message(media(picture(0))), sent_ok())
case(
    "a_picture_and_its_caption",
    MEDIA,
    SMS_SEND,
    CONFIG,
    message(media(picture(0), caption="Here it is.")),
    sent_ok(),
)
# An MMS (RMK-2396): Telnyx documents no limit for its text, which goes as the
# channel cut it.
for name, caption in [
    ("an_mms_text_outside_gsm7_of_1001_characters", EMOJI + "x" * 1000),
    ("an_mms_text_of_1601_characters", "x" * 1601),
]:
    case(name, MEDIA, SMS_SEND, CONFIG, message(media(picture(0), caption=caption)), sent_ok())
case("a_text_and_two_pictures", MEDIA, SMS_SEND, CONFIG, message(pictures(2, "Look:")), sent_ok())
case("twelve_pictures", MEDIA, SMS_SEND, CONFIG, message(pictures(12)), sent_ok())
case(
    "a_picture_and_a_messaging_profile",
    MEDIA,
    SMS_SEND,
    PROFILE,
    message(media(picture(0))),
    sent_ok(),
)

# -- What Telnyx answers ----------------------------------------------------------------

case("an_answer_of_201", SENT, SMS_SEND, CONFIG, message(), sent_ok(status=201))
case("an_answer_without_data", SENT, SMS_SEND, CONFIG, message(), answer({}))
case("data_without_an_id", SENT, SMS_SEND, CONFIG, message(), answer({"data": {"type": "SMS"}}))
case("an_id_that_is_null", SENT, SMS_SEND, CONFIG, message(), sent_ok(None))

FAILS = "send fails"
case("an_id_that_is_no_text", FAILS, SMS_SEND, CONFIG, message(), sent_ok(42))
case("data_that_is_null", FAILS, SMS_SEND, CONFIG, message(), answer({"data": None}))
case("data_that_is_a_list", FAILS, SMS_SEND, CONFIG, message(), answer({"data": []}))
case("an_answer_that_is_a_list", FAILS, SMS_SEND, CONFIG, message(), answer([]))
case(
    "an_answer_that_is_no_json",
    FAILS,
    SMS_SEND,
    CONFIG,
    message(),
    page("OK", 200, "text/plain"),
)

# -- A refusal ------------------------------------------------------------------------------

REFUSAL = "send refusal"
case(
    "a_refusal_that_names_its_error",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, errors(telnyx_error())),
)
case(
    "a_refusal_of_two_errors",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, errors(telnyx_error("40305"), telnyx_error("40310"))),
)
case(
    "a_refusal_whose_error_has_no_code",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, errors({"detail": "Something is wrong."})),
)
case(
    "a_refusal_whose_error_has_no_detail",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, errors({"code": "10015"})),
)
case(
    "a_refusal_whose_code_is_a_number",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, errors(telnyx_error(40310))),
)
case(
    "a_refusal_without_errors",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, {"errors": []}),
)
case("a_refusal_of_nothing_said", REFUSAL, SMS_SEND, CONFIG, message(), refused(400, {}))
case(
    "a_refusal_whose_errors_are_no_list",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, {"errors": "bad"}),
)
case(
    "a_refusal_that_repeats_the_key",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, errors(telnyx_error("10009", f"The key {KEY} is not allowed."))),
)
case(
    "a_refusal_that_is_no_json",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    page("Bad Request", 400, "text/plain"),
)

STATUS = "send status"
case(
    "an_unknown_key",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(401, errors(telnyx_error("10009", "Authentication failed"))),
)
case(
    "a_forbidden_sender",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(403, errors(telnyx_error("10010", "Forbidden"))),
)
case(
    "an_unknown_resource",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(404, errors(telnyx_error("10005", "Not found"))),
)
case(
    "too_many_requests",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(429, errors(telnyx_error("10011", "Too many requests"))),
)
case(
    "a_refusal_of_422",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(422, errors(telnyx_error("40002", "Message too long"))),
)
case("a_server_error", STATUS, SMS_SEND, CONFIG, message(), page("<html>oops</html>", 500))

# -- The transport ---------------------------------------------------------------------------

FAILED = "send transport"
case("refused", FAILED, SMS_SEND, CONFIG, message(), REFUSED)
case("timed_out", FAILED, SMS_SEND, CONFIG, message(), TIMED_OUT)
case("reset", FAILED, SMS_SEND, CONFIG, message(), Reply(failure=RESET))
case("lost_midway", FAILED, SMS_SEND, CONFIG, message(), half({"data": {"id": "m-1"}}, LOST))
case("timed_out_midway", FAILED, SMS_SEND, CONFIG, message(), half({"data": {"id": "m"}}, TIMEOUT))

# -- The configuration -------------------------------------------------------------------------

CONFIGURED = "send config"
case(
    "another_host",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "api_base_url": "https://telnyx.example.com"},
    message(),
    sent_ok(),
)
case(
    "a_host_ending_in_a_slash",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "api_base_url": "https://telnyx.example.com/base/"},
    message(),
    sent_ok(),
)
case(
    "a_local_host",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "api_base_url": "http://[::1]:8099"},
    message(),
    sent_ok(),
)
case(
    "the_configuration_s_timeouts",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "timeout": 12.5, "connect_timeout": 2},
    message(),
    sent_ok(),
)
REFUSED_CONFIG = "refused config"
case(
    "a_host_over_http_elsewhere",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "http://telnyx.example.com"},
    message(),
)
case(
    "a_host_with_credentials",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "https://user:secret@telnyx.example.com"},
    message(),
)
case(
    "a_host_without_a_scheme",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "telnyx.example.com"},
    message(),
)

annotate(
    CASES,
    "questioned",
    {
        "an_id_that_is_no_text": (
            "A possible defect: a 2xx answer whose id is a number raises pydantic's "
            "ValidationError out of send, where every other failure is a result."
        ),
        "data_that_is_null": (
            "A possible defect: a 2xx answer whose data is null raises AttributeError out of "
            "send, after the measure is written."
        ),
        "an_answer_that_is_no_json": (
            "A possible defect: a 2xx answer that is no JSON raises JSONDecodeError out of "
            "send, where every other failure is a result."
        ),
        "a_refusal_that_repeats_the_key": (
            "A possible defect: a 400 refusal's detail is copied into the result's metadata "
            "as Telnyx wrote it, the API key included."
        ),
        "a_refusal_of_422": (
            "A difference to decide: Telnyx's refusals of a message's content come as 422, "
            "which reads as http_422, its error's code and detail dropped; a 400's are kept."
        ),
    },
)
