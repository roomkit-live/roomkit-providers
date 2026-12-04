"""The send cases ``generate_sinch_sms_cases.py`` runs on RoomKit's Python Sinch
SMS provider: what it sends of a message to Sinch's XMS API
(``POST /xms/v1/<service plan>/batches`` on the region's host, JSON, the API
token as a bearer: the sender, the recipient in a list, the text, or an
``mt_media`` body of one or several media URLs and their message), what it
reads of the answer (the batch's ``id``), what it refuses before any request,
and the result it gives for a refusal or a failure of the transport.

A request is written as ``twilio_sms_cases`` writes one.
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

PLAN = "0123456789abcdef0123456789abcdef"
CONFIG = {"service_plan_id": PLAN, "api_token": KEY, "from_number": FROM}


def batch(batch_id: Any = "01FC66621XXXXX119Z8PMV1QPQ", status: int = 201) -> Reply:
    """Sinch's answer to a batch it takes."""
    body = {"id": batch_id, "to": [TO], "from": FROM, "canceled": False, "type": "mt_text"}
    return answer(body, status)


def refused(status: int, body: Any) -> Reply:
    """A refusal whose body is JSON, as its text."""
    return Reply(status=status, headers={"content-type": "application/json"}, text=json.dumps(body))


def sinch_error(code: Any = "syntax_invalid_parameter_format", words: Any = None) -> dict:
    words = words if words is not None else "Parameter 'to' has invalid format"
    return {"code": code, "text": words}


SENT = "send answer"

# -- A message -----------------------------------------------------------------------

case("a_text_message", SENT, SMS_SEND, CONFIG, message(), batch())
case("a_sender_of_the_call", SENT, SMS_SEND, CONFIG, message(from_="+15145550000"), batch())
case("an_empty_sender_of_the_call", SENT, SMS_SEND, CONFIG, message(from_=""), batch())
case("a_short_code_sender", SENT, SMS_SEND, {**CONFIG, "from_number": "12345"}, message(), batch())
case("a_recipient_not_in_e164", SENT, SMS_SEND, CONFIG, message(to="514 555-9999"), batch())
case(
    "text_beyond_ascii",
    SENT,
    SMS_SEND,
    CONFIG,
    message(text("Votre commande est partie ✓ 📦\nÀ bientôt.")),
    batch(),
)
case("a_long_text", SENT, SMS_SEND, CONFIG, message(text("x" * 2000)), batch())

BODY = "send body"
case("a_rich_message", BODY, SMS_SEND, CONFIG, message(rich("<p>Hi</p>", format="html")), batch())
case(
    "a_system_message",
    BODY,
    SMS_SEND,
    CONFIG,
    message({"type": "system", "body": "The room was closed."}),
    batch(),
)
case(
    "a_template_and_its_body",
    BODY,
    SMS_SEND,
    CONFIG,
    message({"type": "template", "template_id": "code", "body": "Your code is 1234."}),
    batch(),
)
case(
    "a_composite_of_texts",
    BODY,
    SMS_SEND,
    CONFIG,
    message(composite(text("Hello"), text("there"))),
    batch(),
)
for name, content in NOTHING_TO_SEND.items():
    case(name, "refused body", SMS_SEND, CONFIG, message(content))

# -- Media -----------------------------------------------------------------------------

MEDIA = "send media"
case("a_picture", MEDIA, SMS_SEND, CONFIG, message(media(picture(0))), batch())
case(
    "a_picture_and_its_caption",
    MEDIA,
    SMS_SEND,
    CONFIG,
    message(media(picture(0), caption="Here it is.")),
    batch(),
)
case("two_pictures", MEDIA, SMS_SEND, CONFIG, message(pictures(2)), batch())
case("a_text_and_three_pictures", MEDIA, SMS_SEND, CONFIG, message(pictures(3, "Look:")), batch())
case("twelve_pictures", MEDIA, SMS_SEND, CONFIG, message(pictures(12)), batch())
case(
    "a_picture_in_a_composite_of_texts",
    MEDIA,
    SMS_SEND,
    CONFIG,
    message(composite(text("one"), media(picture(0), caption="two"), text("three"))),
    batch(),
)

# -- What Sinch answers -----------------------------------------------------------------

case("an_answer_of_200", SENT, SMS_SEND, CONFIG, message(), batch(status=200))
case("an_answer_without_an_id", SENT, SMS_SEND, CONFIG, message(), answer({"canceled": False}, 201))
case("an_id_that_is_null", SENT, SMS_SEND, CONFIG, message(), batch(None))

FAILS = "send fails"
case("an_id_that_is_no_text", FAILS, SMS_SEND, CONFIG, message(), batch(42))
case("an_answer_that_is_a_list", FAILS, SMS_SEND, CONFIG, message(), answer([], 201))
case(
    "an_answer_that_is_no_json",
    FAILS,
    SMS_SEND,
    CONFIG,
    message(),
    page("Created", 201, "text/plain"),
)

# -- A refusal ------------------------------------------------------------------------------

REFUSAL = "send refusal"
case(
    "a_refusal_that_names_its_error",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, sinch_error()),
)
case(
    "a_refusal_without_a_code",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, {"text": "Bad request."}),
)
case(
    "a_refusal_without_a_text",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, {"code": "missing_body"}),
)
case(
    "a_refusal_whose_code_is_a_number",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, sinch_error(400)),
)
case(
    "a_refusal_that_repeats_the_key",
    REFUSAL,
    SMS_SEND,
    CONFIG,
    message(),
    refused(400, sinch_error("unauthorized", f"Token {KEY} may not send from {FROM}")),
)
case("a_refusal_of_nothing_said", REFUSAL, SMS_SEND, CONFIG, message(), refused(400, {}))
case("a_refusal_that_is_a_list", REFUSAL, SMS_SEND, CONFIG, message(), refused(400, ["bad"]))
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
    "an_unknown_token",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(401, sinch_error("unauthorized", "Unauthorized")),
)
case(
    "a_forbidden_sender",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(403, sinch_error("forbidden", "Forbidden")),
)
case(
    "an_unknown_service_plan",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(404, sinch_error("not_found", "Not found")),
)
case(
    "too_many_requests",
    STATUS,
    SMS_SEND,
    CONFIG,
    message(),
    refused(429, sinch_error("too_many_requests", "Slow down")),
)
case("a_server_error", STATUS, SMS_SEND, CONFIG, message(), page("<html>oops</html>", 500))

# -- The transport ---------------------------------------------------------------------------

FAILED = "send transport"
case("refused", FAILED, SMS_SEND, CONFIG, message(), REFUSED)
case("timed_out", FAILED, SMS_SEND, CONFIG, message(), TIMED_OUT)
case("reset", FAILED, SMS_SEND, CONFIG, message(), Reply(failure=RESET))
case("lost_midway", FAILED, SMS_SEND, CONFIG, message(), half({"id": "b-1"}, LOST))
case("timed_out_midway", FAILED, SMS_SEND, CONFIG, message(), half({"id": "b-1"}, TIMEOUT))

# -- The configuration -------------------------------------------------------------------------

CONFIGURED = "send config"
for region in ("eu", "au", "br", "ca"):
    case(
        f"the_{region}_region",
        CONFIGURED,
        SMS_SEND,
        {**CONFIG, "region": region},
        message(),
        batch(),
    )
case(
    "another_host",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "api_base_url": "https://sms.example.com"},
    message(),
    batch(),
)
case(
    "another_host_and_a_region",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "region": "eu", "api_base_url": "https://sms.example.com/base/"},
    message(),
    batch(),
)
case(
    "a_local_host",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "api_base_url": "http://localhost:8099"},
    message(),
    batch(),
)
case(
    "the_configuration_s_timeouts",
    CONFIGURED,
    SMS_SEND,
    {**CONFIG, "timeout": 12.5, "connect_timeout": 2},
    message(),
    batch(),
)
REFUSED_CONFIG = "refused config"
case(
    "an_unknown_region",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "region": "us-east"},
    message(),
)
case(
    "a_region_in_capitals",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "region": "EU"},
    message(),
)
case(
    "a_host_over_http_elsewhere",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "http://sms.example.com"},
    message(),
)
case(
    "a_host_with_credentials",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "https://user:secret@sms.example.com"},
    message(),
)
case(
    "a_host_without_a_scheme",
    REFUSED_CONFIG,
    SMS_SEND,
    {**CONFIG, "api_base_url": "sms.example.com"},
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
        "an_answer_that_is_a_list": (
            "A possible defect: a 2xx answer that is a JSON list raises AttributeError out of "
            "send, after the measure is written."
        ),
        "an_answer_that_is_no_json": (
            "A possible defect: a 2xx answer that is no JSON raises JSONDecodeError out of "
            "send, where every other failure is a result."
        ),
        "a_refusal_that_repeats_the_key": (
            "A possible defect: a 400 refusal's text is copied into the result's metadata as "
            "Sinch wrote it, the API token included."
        ),
        "twelve_pictures": (
            "A difference to decide: every media URL is sent, with no bound, the first one "
            "twice (url, and urls)."
        ),
    },
)
