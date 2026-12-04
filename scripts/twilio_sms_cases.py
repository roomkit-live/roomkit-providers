"""The send cases ``generate_twilio_sms_cases.py`` runs on RoomKit's Python
Twilio SMS provider: what it sends of a message to Twilio's Messages API
(``POST /2010-04-01/Accounts/<sid>/Messages.json``, a form, the account's sid
and auth token as Basic credentials: the recipient, the text, up to ten media
URLs, the sender or the messaging service), what it reads of the answer (the
message's ``sid``), what it refuses before any request, and the result it
gives for a refusal or a failure of the transport.

A request is the content of the event the room delivers, the recipient, and
the sender the channel passes (``None`` where it passes none).
"""

from __future__ import annotations

import json
from typing import Any

from sms_capture import (
    FROM,
    NOTHING_TO_SEND,
    TO,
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

SID = "AC-placeholder-not-an-account-sid"
CONFIG = {"account_sid": SID, "auth_token": KEY, "from_number": FROM}
SERVICE = {**CONFIG, "messaging_service_sid": "MG0123456789abcdef0123456789abcdef"}


def created(sid: Any = "SM0001", status: int = 201, **fields: Any) -> Reply:
    """Twilio's answer to a message it takes: the message resource."""
    return answer({"sid": sid, "status": "queued", "to": TO, **fields}, status)


def refused(status: int, body: Any) -> Reply:
    """A refusal whose body is JSON, as its text."""
    return Reply(status=status, headers={"content-type": "application/json"}, text=json.dumps(body))


def twilio_error(code: Any, words: str, status: int = 400) -> dict[str, Any]:
    return {
        "code": code,
        "message": words,
        "more_info": f"https://www.twilio.com/docs/errors/{code}",
        "status": status,
    }


SENT = "send answer"

# -- A message -----------------------------------------------------------------------

case("a_text_message", SENT, SMS_SEND, CONFIG, message(), created())
case("a_sender_of_the_call", SENT, SMS_SEND, CONFIG, message(from_="+15145550000"), created())
case("an_empty_sender_of_the_call", SENT, SMS_SEND, CONFIG, message(from_=""), created())
case(
    "an_empty_sender_and_recipient",
    SENT,
    SMS_SEND,
    {**CONFIG, "from_number": ""},
    message(to="", from_=""),
    created(),
)
case(
    "a_messaging_service",
    SENT,
    SMS_SEND,
    SERVICE,
    message(),
    created(),
)
case(
    "a_messaging_service_and_a_sender_of_the_call",
    SENT,
    SMS_SEND,
    SERVICE,
    message(from_="+15145550000"),
    created(),
)
case(
    "an_empty_messaging_service",
    SENT,
    SMS_SEND,
    {**CONFIG, "messaging_service_sid": ""},
    message(),
    created(),
)
case("a_recipient_not_in_e164", SENT, SMS_SEND, CONFIG, message(to="514 555-9999"), created())
case(
    "text_beyond_ascii",
    SENT,
    SMS_SEND,
    CONFIG,
    message(text("Votre commande est partie ✓ 📦\nÀ bientôt.")),
    created(),
)
case(
    "text_a_form_escapes",
    SENT,
    SMS_SEND,
    CONFIG,
    message(text("a+b=c & d%20e ~*'()!;/?:@$,#[]")),
    created(),
)
case("a_long_text", SENT, SMS_SEND, CONFIG, message(text("x" * 1700)), created())

# -- What the body is made of -----------------------------------------------------------

BODY = "send body"

# What Twilio takes of a body (RMK-2396): 1600 GSM-7 septets, a character of
# the extension table taking two; 1600 UTF-16 units once a character is outside
# GSM-7, as the API takes them (past the glossary's 700), but a cut to 1600
# that keeps GSM-7 alone is cut to 1600 septets instead; 1600 characters to a
# whatsapp: address, whatever the encoding.
EMOJI = "\N{GRINNING FACE}"
EURO = "\N{EURO SIGN}"
EXTENSION = EURO * 400
WHATSAPP = f"whatsapp:{TO}"
for name, body, to in [
    ("a_text_of_1600_septets", "x" * 1600, TO),
    ("a_text_of_1601_septets", "x" * 1601, TO),
    ("a_text_outside_gsm7_of_701_units", EMOJI + "x" * 699, TO),
    ("a_text_outside_gsm7_of_1600_units", EMOJI + "x" * 1598, TO),
    ("a_text_outside_gsm7_of_1601_units", EMOJI + "x" * 1599, TO),
    ("extension_characters_of_1600_septets", EXTENSION + "[" * 400, TO),
    ("extension_characters_of_1602_septets", EXTENSION + "[" * 401, TO),
    ("a_text_cut_in_gsm7_before_a_character_outside_it", EURO * 1599 + EMOJI, TO),
    ("a_whatsapp_text_of_1600_characters", "x" * 1600, WHATSAPP),
    ("a_whatsapp_text_of_1601_characters", "x" * 1601, WHATSAPP),
    ("a_whatsapp_text_outside_gsm7_of_1601_characters", EMOJI * 1601, WHATSAPP),
]:
    case(name, BODY, SMS_SEND, CONFIG, message(text(body), to=to), created())
case("a_rich_message", BODY, SMS_SEND, CONFIG, message(rich("<p>Hi</p>", format="html")), created())
case(
    "a_rich_message_and_its_plain_text",
    BODY,
    SMS_SEND,
    CONFIG,
    message(rich("**Hi**", plain_text="Hi")),
    created(),
)
case(
    "a_system_message",
    BODY,
    SMS_SEND,
    CONFIG,
    message({"type": "system", "body": "The room was closed.", "code": "closed"}),
    created(),
)
case(
    "a_template_and_its_body",
    BODY,
    SMS_SEND,
    CONFIG,
    message({"type": "template", "template_id": "code", "body": "Your code is 1234."}),
    created(),
)
case(
    "a_composite_of_texts",
    BODY,
    SMS_SEND,
    CONFIG,
    message(composite(text("Hello"), text(""), text("there"))),
    created(),
)
case(
    "a_nested_composite",
    BODY,
    SMS_SEND,
    CONFIG,
    message(composite(text("Look:"), composite(text("inside"), media(picture(0))))),
    created(),
)
for name, content in NOTHING_TO_SEND.items():
    case(name, "refused body", SMS_SEND, CONFIG, message(content))

# -- Media -----------------------------------------------------------------------------

MEDIA = "send media"
case("a_picture", MEDIA, SMS_SEND, CONFIG, message(media(picture(0))), created())
case(
    "a_picture_and_its_caption",
    MEDIA,
    SMS_SEND,
    CONFIG,
    message(media(picture(0), caption="Here it is.")),
    created(),
)
# An MMS (RMK-2396): Twilio takes 1600 characters of its body, which it does
# not segment, whatever the encoding: 900 emoji, 1800 UTF-16 units, go whole.
for name, caption in [
    ("an_mms_text_outside_gsm7_of_1800_units", EMOJI * 900),
    ("an_mms_text_of_1601_characters", "x" * 1601),
]:
    case(name, MEDIA, SMS_SEND, CONFIG, message(media(picture(0), caption=caption)), created())
case("two_pictures", MEDIA, SMS_SEND, CONFIG, message(pictures(2)), created())
case(
    "a_text_and_two_pictures",
    MEDIA,
    SMS_SEND,
    CONFIG,
    message(pictures(2, caption="Look:")),
    created(),
)
case("ten_pictures", MEDIA, SMS_SEND, CONFIG, message(pictures(10)), created())
case("eleven_pictures", MEDIA, SMS_SEND, CONFIG, message(pictures(11, caption="All")), created())
case(
    "captions_of_pictures_in_a_composite",
    MEDIA,
    SMS_SEND,
    CONFIG,
    message(composite(media(picture(0), caption="one"), text("and"), media(picture(1)))),
    created(),
)
case(
    "a_picture_and_a_location",
    MEDIA,
    SMS_SEND,
    CONFIG,
    message(composite(media(picture(0)), {"type": "location", "latitude": 1.0, "longitude": 2.0})),
    created(),
)
case(
    "a_picture_through_a_messaging_service",
    MEDIA,
    SMS_SEND,
    SERVICE,
    message(media(picture(0))),
    created(),
)

# -- What Twilio answers ----------------------------------------------------------------

case("an_answer_of_200", SENT, SMS_SEND, CONFIG, message(), created(status=200))
case("an_answer_without_a_sid", SENT, SMS_SEND, CONFIG, message(), answer({"status": "queued"}))
case("a_sid_that_is_null", SENT, SMS_SEND, CONFIG, message(), created(None))
case("an_empty_sid", SENT, SMS_SEND, CONFIG, message(), created(""))

FAILS = "send fails"
case("a_sid_that_is_no_text", FAILS, SMS_SEND, CONFIG, message(), created(42))
case("an_answer_that_is_a_list", FAILS, SMS_SEND, CONFIG, message(), answer([], 201))
case(
    "an_answer_that_is_no_json",
    FAILS,
    SMS_SEND,
    CONFIG,
    message(),
    page("<Response/>", 201, "application/xml"),
)
case("an_empty_answer", FAILS, SMS_SEND, CONFIG, message(), page("", 201, "text/plain"))

# -- A refusal ------------------------------------------------------------------------------

REFUSAL = "send refusal"
case(
    "a_refusal_that_names_its_error",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, twilio_error(21211, "The 'To' number 514 is not a valid phone number.")),
)
case(
    "a_refusal_whose_code_is_text",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, twilio_error("21610", "Attempt to send to unsubscribed recipient")),
)
case(
    "a_refusal_without_a_code",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, {"message": "Bad request.", "status": 400}),
)
case(
    "a_refusal_without_a_message",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, {"code": 21602, "status": 400}),
)
case(
    "a_refusal_whose_code_is_null",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, {"code": None, "message": None}),
)
case(
    "a_refusal_whose_message_is_no_text",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, {"code": 21211, "message": {"text": "nested"}}),
)
case(
    "a_refusal_that_repeats_the_key",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, twilio_error(20003, f"Authenticate with {SID}:{KEY} failed.")),
)
case("a_refusal_of_nothing_said", REFUSAL, SMS_SEND, CONFIG, message(), refused(400, {}))
case("a_refusal_that_is_a_list", REFUSAL, SMS_SEND, CONFIG, message(), refused(400, [1]))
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
    "an_unknown_account",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(401, twilio_error(20003, "Authenticate", 401)),
)
case(
    "a_forbidden_sender",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(403, twilio_error(20403, "Permission denied", 403)),
)
case(
    "an_unknown_resource",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(404, twilio_error(20404, "The requested resource was not found", 404)),
)
case(
    "too_many_requests",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(429, twilio_error(20429, "Too Many Requests", 429)),
)
case("a_server_error", STATUS, SMS_SEND, CONFIG, message(), page("<html>oops</html>", 500))
case("a_service_unavailable", STATUS, SMS_SEND, CONFIG, message(), page("", 503, "text/plain"))
# A timeout and a conflict the server answered may pass on a retry (RMK-2404).
case("a_request_timeout", STATUS, SMS_SEND, CONFIG, message(), page("", 408, "text/plain"))
case("a_conflict", STATUS, SMS_SEND, CONFIG, message(), page("", 409, "text/plain"))
case(
    "a_redirect",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    Reply(status=302, headers={"location": "https://elsewhere.example/send"}, text=""),
)

# -- The transport ---------------------------------------------------------------------------

FAILED = "send transport"
case("refused", FAILED, SMS_SEND, CONFIG, message(), REFUSED)
case("timed_out", FAILED, SMS_SEND, CONFIG, message(), TIMED_OUT)
case("reset", FAILED, SMS_SEND, CONFIG, message(), Reply(failure=RESET))
case("lost_midway", FAILED, SMS_SEND, CONFIG, message(), half({"sid": "SM0001"}, LOST))
case("timed_out_midway", FAILED, SMS_SEND, CONFIG, message(), half({"sid": "SM0001"}, TIMEOUT))

# -- The configuration -------------------------------------------------------------------------

CONFIGURED = "send config"
case(
    "another_host",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "api_base_url": "https://twilio.example.com"},
    message(),
    created(),
)
case(
    "a_host_ending_in_a_slash",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "api_base_url": "https://twilio.example.com/base/"},
    message(),
    created(),
)
case(
    "a_local_host",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "api_base_url": "http://127.0.0.1:8099"},
    message(),
    created(),
)
case(
    "the_configuration_s_timeouts",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "timeout": 12.5, "connect_timeout": 2},
    message(),
    created(),
)
case(
    "an_account_sid_that_is_a_path",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "account_sid": "AC1/../../other"},
    message(),
    created(),
)
REFUSED_CONFIG = "refused config"
case(
    "a_host_over_http_elsewhere",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "http://twilio.example.com"},
    message(),
)
case(
    "a_host_with_credentials",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "https://user:secret@twilio.example.com"},
    message(),
)
case(
    "a_host_without_a_scheme",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "twilio.example.com"},
    message(),
)
case(
    "a_configuration_without_a_sender",
    REFUSED_CONFIG,
    SMS_SEND,
    {"account_sid": SID, "auth_token": KEY},
    message(),
)

annotate(
    CASES,
    "questioned",
    {
        "a_sid_that_is_no_text": (
            "A possible defect: a 2xx answer whose sid is a number raises pydantic's "
            "ValidationError out of send, where every other failure is a result."
        ),
        "an_answer_that_is_a_list": (
            "A possible defect: a 2xx answer that is a JSON list raises AttributeError out of "
            "send, after the measure is written."
        ),
        "an_answer_that_is_no_json": (
            "A possible defect: a 2xx answer that is no JSON raises JSONDecodeError out of "
            "send, where every other failure is a result."
        ),
        "an_empty_answer": (
            "A possible defect: an empty 2xx answer raises JSONDecodeError out of send."
        ),
        "a_refusal_that_repeats_the_key": (
            "A possible defect: a 400 refusal's message is copied into the result's metadata "
            "as Twilio wrote it, the auth token included."
        ),
        "a_nested_composite": (
            "A difference to decide: the text of a composite inside a composite is sent, its "
            "picture is not: media URLs are read from the outer composite only."
        ),
        "a_rich_message": (
            "A difference to decide: a rich message's body is sent as it is, markup included, "
            "its plain_text ignored."
        ),
        "an_account_sid_that_is_a_path": (
            "A difference to decide: the account sid is written into the URL's path as it is, "
            "and httpx resolves its dot segments."
        ),
    },
)
