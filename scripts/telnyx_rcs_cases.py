"""The send and capability cases ``generate_telnyx_rcs_cases.py`` runs on
RoomKit's Python Telnyx RCS provider: what it sends of a message to Telnyx's
API (``POST /v2/messages``, JSON, the API key as a bearer: the RCS agent as
the sender, the recipient, the type ``RCS``, the text, the media URLs, the
messaging profile, and ``auto_detect: false`` where the send allows no
fallback to SMS), what it reads of the answer (``data.id``, and ``data.type``
for the channel that carried it), the result it gives for a refusal or a
failure of the transport; and what ``check_capability`` asks Telnyx of a
number (``GET /v2/messaging/rcs/capabilities/<agent>/<number>``) and answers.

A request is written as ``twilio_rcs_cases`` writes one.
"""

from __future__ import annotations

import json
from typing import Any

from rcs_capture import capability, message
from sms_capture import (
    NOTHING_TO_SEND,
    composite,
    media,
    picture,
    pictures,
    rich,
    text,
)
from wire_capture import (
    KEY,
    LOST,
    RCS_CAPABILITY,
    RCS_SEND,
    REFUSED,
    RESET,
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

AGENT = "roomkit_test_agent"
CONFIG = {"api_key": KEY, "agent_id": AGENT}
PROFILE = {**CONFIG, "messaging_profile_id": "40017a2e-1111-2222-3333-444455556666"}
MESSAGE_ID = "40385f64-5717-4562-b3fc-2c963f66afa6"


def sent_ok(message_id: Any = MESSAGE_ID, status: int = 200, kind: Any = "RCS") -> Reply:
    """Telnyx's answer to a message it takes: the message, under ``data``,
    its ``type`` the channel that carries it."""
    data = {"id": message_id, "record_type": "message", "direction": "outbound", "type": kind}
    return answer({"data": data}, status)


def refused(status: int, body: Any) -> Reply:
    """A refusal whose body is JSON, as its text."""
    return Reply(status=status, headers={"content-type": "application/json"}, text=json.dumps(body))


def errors(*found: dict[str, Any]) -> dict[str, Any]:
    return {"errors": list(found)}


def telnyx_error(code: Any = "40310", detail: Any = "The 'to' address should be +E.164.") -> dict:
    return {"code": code, "title": "Invalid 'to' address", "detail": detail}


def capable(enabled: Any = True, **more: Any) -> Reply:
    """Telnyx's answer to a check of a number: its capabilities, under
    ``data``."""
    data = {"agent_id": AGENT, "phone_number": "+15145559999", "rcs_enabled": enabled, **more}
    return answer({"data": data})


SENT = "send answer"

# -- A message -----------------------------------------------------------------------

case("a_text_message", SENT, RCS_SEND, CONFIG, message(), sent_ok())
case("a_message_with_no_fallback", SENT, RCS_SEND, CONFIG, message(fallback=False), sent_ok())
case("a_fallback_that_is_none", SENT, RCS_SEND, CONFIG, message(fallback=None), sent_ok())
case("a_messaging_profile", SENT, RCS_SEND, PROFILE, message(), sent_ok())
case(
    "an_empty_messaging_profile",
    SENT,
    RCS_SEND,
    {**CONFIG, "messaging_profile_id": ""},
    message(),
    sent_ok(),
)
case("an_empty_agent", SENT, RCS_SEND, {**CONFIG, "agent_id": ""}, message(), sent_ok())
case("an_empty_recipient", SENT, RCS_SEND, CONFIG, message(to=""), sent_ok())
case("a_recipient_not_in_e164", SENT, RCS_SEND, CONFIG, message(to="514 555-9999"), sent_ok())
case(
    "text_beyond_ascii",
    SENT,
    RCS_SEND,
    CONFIG,
    message(text("Votre commande est partie ✓ 📦\nÀ bientôt.")),
    sent_ok(),
)
case("a_long_text", SENT, RCS_SEND, CONFIG, message(text("x" * 9000)), sent_ok())

# -- What the body is made of -----------------------------------------------------------

BODY = "send body"

# What Telnyx takes of an RCS text (RMK-2396): 3072 characters, whatever the
# encoding.
EMOJI = "\N{GRINNING FACE}"
for name, body in [
    ("a_text_of_3072_characters", "x" * 3072),
    ("a_text_of_3073_characters", "x" * 3073),
    ("a_text_outside_gsm7_of_3073_characters", EMOJI * 3073),
]:
    case(name, BODY, RCS_SEND, CONFIG, message(text(body)), sent_ok())
case("a_rich_message", BODY, RCS_SEND, CONFIG, message(rich("<p>Hi</p>", format="html")), sent_ok())
case(
    "a_rich_message_and_its_plain_text",
    BODY,
    RCS_SEND,
    CONFIG,
    message(rich("**Hi**", plain_text="Hi")),
    sent_ok(),
)
case(
    "a_template_and_its_body",
    BODY,
    RCS_SEND,
    CONFIG,
    message({"type": "template", "template_id": "code", "body": "Your code is 1234."}),
    sent_ok(),
)
case(
    "a_composite_of_texts",
    BODY,
    RCS_SEND,
    CONFIG,
    message(composite(text("Hello"), text(""), text("there"))),
    sent_ok(),
)
case(
    "a_nested_composite",
    BODY,
    RCS_SEND,
    CONFIG,
    message(composite(text("Look:"), composite(text("inside"), media(picture(0))))),
    sent_ok(),
)
for name, content in NOTHING_TO_SEND.items():
    case(name, "refused body", RCS_SEND, CONFIG, message(content))

# -- Media -----------------------------------------------------------------------------

MEDIA = "send media"
case("a_picture", MEDIA, RCS_SEND, CONFIG, message(media(picture(0))), sent_ok())
case(
    "a_picture_and_its_caption",
    MEDIA,
    RCS_SEND,
    CONFIG,
    message(media(picture(0), caption="Here it is.")),
    sent_ok(),
)
case("a_text_and_two_pictures", MEDIA, RCS_SEND, CONFIG, message(pictures(2, "Look:")), sent_ok())
case("twelve_pictures", MEDIA, RCS_SEND, CONFIG, message(pictures(12)), sent_ok())
case(
    "a_picture_with_no_fallback",
    MEDIA,
    RCS_SEND,
    PROFILE,
    message(media(picture(0)), fallback=False),
    sent_ok(),
)

# -- What Telnyx answers ----------------------------------------------------------------

case("an_answer_of_201", SENT, RCS_SEND, CONFIG, message(), sent_ok(status=201))
case("a_message_carried_over_sms", SENT, RCS_SEND, CONFIG, message(), sent_ok(kind="SMS"))
case("a_message_carried_over_mms", SENT, RCS_SEND, CONFIG, message(), sent_ok(kind="MMS"))
case("a_type_in_lower_case", SENT, RCS_SEND, CONFIG, message(), sent_ok(kind="rcs"))
case("a_type_that_is_null", SENT, RCS_SEND, CONFIG, message(), sent_ok(kind=None))
case(
    "data_without_a_type",
    SENT,
    RCS_SEND,
    CONFIG,
    message(),
    answer({"data": {"id": MESSAGE_ID}}),
)
case("an_answer_without_data", SENT, RCS_SEND, CONFIG, message(), answer({}))
case("an_id_that_is_null", SENT, RCS_SEND, CONFIG, message(), sent_ok(None))

FAILS = "send fails"
case("an_id_that_is_no_text", FAILS, RCS_SEND, CONFIG, message(), sent_ok(42))
case("data_that_is_null", FAILS, RCS_SEND, CONFIG, message(), answer({"data": None}))
case("data_that_is_a_list", FAILS, RCS_SEND, CONFIG, message(), answer({"data": []}))
case("an_answer_that_is_a_list", FAILS, RCS_SEND, CONFIG, message(), answer([]))
case(
    "an_answer_that_is_no_json",
    FAILS,
    RCS_SEND,
    CONFIG,
    message(),
    page("<html>ok</html>", 200),
)

# -- A refusal ------------------------------------------------------------------------------

REFUSAL = "send refusal"
case(
    "a_refusal_that_names_its_error",
    REFUSAL,
    RCS_SEND,
    CONFIG,
    message(),
    refused(400, errors(telnyx_error())),
)
case(
    "a_refusal_of_two_errors",
    REFUSAL,
    RCS_SEND,
    CONFIG,
    message(),
    refused(400, errors(telnyx_error("40305"), telnyx_error("40310"))),
)
case(
    "a_refusal_whose_error_has_no_code",
    REFUSAL,
    RCS_SEND,
    CONFIG,
    message(),
    refused(400, errors({"detail": "Something is wrong."})),
)
case(
    "a_refusal_whose_error_has_no_detail",
    REFUSAL,
    RCS_SEND,
    CONFIG,
    message(),
    refused(400, errors({"code": "10015"})),
)
case(
    "a_refusal_whose_code_is_a_number",
    REFUSAL,
    RCS_SEND,
    CONFIG,
    message(),
    refused(400, errors(telnyx_error(40310))),
)
case(
    "a_refusal_whose_code_is_null",
    REFUSAL,
    RCS_SEND,
    CONFIG,
    message(),
    refused(400, errors(telnyx_error(None, None))),
)
case(
    "a_refusal_without_errors",
    REFUSAL,
    RCS_SEND,
    CONFIG,
    message(),
    refused(400, {"errors": []}),
)
case("a_refusal_of_nothing_said", REFUSAL, RCS_SEND, CONFIG, message(), refused(400, {}))
case(
    "a_refusal_whose_errors_are_no_list",
    REFUSAL,
    RCS_SEND,
    CONFIG,
    message(),
    refused(400, {"errors": "bad"}),
)
case(
    "a_refusal_whose_error_is_no_object",
    REFUSAL,
    RCS_SEND,
    CONFIG,
    message(),
    refused(400, {"errors": ["bad"]}),
)
case("a_refusal_that_is_a_list", REFUSAL, RCS_SEND, CONFIG, message(), refused(400, [1]))
case(
    "a_refusal_that_repeats_the_key",
    REFUSAL,
    RCS_SEND,
    CONFIG,
    message(),
    refused(400, errors(telnyx_error("10009", f"The key {KEY} is not allowed."))),
)
case(
    "a_refusal_that_is_no_json",
    REFUSAL,
    RCS_SEND,
    CONFIG,
    message(),
    page("Bad Request", 400, "text/plain"),
)

STATUS = "send status"
case(
    "an_unknown_key",
    STATUS,
    RCS_SEND,
    CONFIG,
    message(),
    refused(401, errors(telnyx_error("10009", "Authentication failed"))),
)
case(
    "a_forbidden_agent",
    STATUS,
    RCS_SEND,
    CONFIG,
    message(),
    refused(403, errors(telnyx_error("10010", "Forbidden"))),
)
case(
    "a_refusal_of_422",
    STATUS,
    RCS_SEND,
    CONFIG,
    message(),
    refused(422, errors(telnyx_error("40305", "Invalid 'from' address"))),
)
case(
    "too_many_requests",
    STATUS,
    RCS_SEND,
    CONFIG,
    message(),
    refused(429, errors(telnyx_error("10011", "Too many requests"))),
)
case("a_server_error", STATUS, RCS_SEND, CONFIG, message(), page("<html>oops</html>", 500))
case("a_service_unavailable", STATUS, RCS_SEND, CONFIG, message(), page("", 503, "text/plain"))
case(
    "a_redirect",
    STATUS,
    RCS_SEND,
    CONFIG,
    message(),
    Reply(status=302, headers={"location": "https://elsewhere.example/send"}, text=""),
)

# -- The transport ---------------------------------------------------------------------------

FAILED = "send transport"
case("refused", FAILED, RCS_SEND, CONFIG, message(), REFUSED)
case("timed_out", FAILED, RCS_SEND, CONFIG, message(), TIMED_OUT)
case("reset", FAILED, RCS_SEND, CONFIG, message(), Reply(failure=RESET))
case("lost_midway", FAILED, RCS_SEND, CONFIG, message(), half({"data": {"id": "m-1"}}, LOST))
case("timed_out_midway", FAILED, RCS_SEND, CONFIG, message(), half({"data": {"id": "m"}}, TIMEOUT))

# -- The configuration -------------------------------------------------------------------------

CONFIGURED = "send config"
case(
    "another_host",
    CONFIGURED,
    RCS_SEND,
    {**CONFIG, "api_base_url": "https://telnyx.example.com"},
    message(),
    sent_ok(),
)
case(
    "a_host_ending_in_a_slash",
    CONFIGURED,
    RCS_SEND,
    {**CONFIG, "api_base_url": "https://telnyx.example.com/base/"},
    message(),
    sent_ok(),
)
case(
    "a_local_host",
    CONFIGURED,
    RCS_SEND,
    {**CONFIG, "api_base_url": "http://[::1]:8099"},
    message(),
    sent_ok(),
)
case(
    "the_configuration_s_timeouts",
    CONFIGURED,
    RCS_SEND,
    {**CONFIG, "timeout": 12.5, "connect_timeout": 2},
    message(),
    sent_ok(),
)
REFUSED_CONFIG = "refused config"
case(
    "a_host_over_http_elsewhere",
    REFUSED_CONFIG,
    RCS_SEND,
    {**CONFIG, "api_base_url": "http://telnyx.example.com"},
    message(),
)
case(
    "a_host_with_credentials",
    REFUSED_CONFIG,
    RCS_SEND,
    {**CONFIG, "api_base_url": "https://user:secret@telnyx.example.com"},
    message(),
)
case(
    "a_host_without_a_scheme",
    REFUSED_CONFIG,
    RCS_SEND,
    {**CONFIG, "api_base_url": "telnyx.example.com"},
    message(),
)
case(
    "a_configuration_without_an_agent",
    REFUSED_CONFIG,
    RCS_SEND,
    {"api_key": KEY},
    message(),
)

# -- A number's capability ------------------------------------------------------------------

CAPABLE = "capability answer"
case("a_number_that_takes_rcs", CAPABLE, RCS_CAPABILITY, CONFIG, capability(), capable())
case(
    "a_number_that_does_not",
    CAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    capable(False),
)
case(
    "capabilities_without_rcs_enabled",
    CAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    answer({"data": {"agent_id": AGENT}}),
)
case(
    "an_rcs_enabled_that_is_text",
    CAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    capable("false"),
)
case(
    "an_rcs_enabled_that_is_zero",
    CAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    capable(0),
)
case(
    "an_rcs_enabled_that_is_null",
    CAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    capable(None),
)
case(
    "a_capability_answer_without_data",
    CAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    answer({}),
)
case(
    "a_number_not_in_e164",
    CAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability("514 555-9999"),
    capable(),
)
case(
    "a_number_a_path_reads",
    CAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability("+1514/../../x?y#z"),
    capable(),
)
case("an_empty_number", CAPABLE, RCS_CAPABILITY, CONFIG, capability(""), capable())
case(
    "another_host_of_a_capability",
    CAPABLE,
    RCS_CAPABILITY,
    {**CONFIG, "api_base_url": "https://telnyx.example.com/base/"},
    capability(),
    capable(),
)
case(
    "an_agent_a_path_reads",
    CAPABLE,
    RCS_CAPABILITY,
    {**CONFIG, "agent_id": "agent/../other"},
    capability(),
    capable(),
)

UNCAPABLE = "capability refusal"
case(
    "an_unknown_number",
    UNCAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    refused(404, errors(telnyx_error("10005", "Resource not found"))),
)
case(
    "an_unknown_key_of_a_capability",
    UNCAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    refused(401, errors(telnyx_error("10009", "Authentication failed"))),
)
case(
    "a_server_error_of_a_capability",
    UNCAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    page("<html>oops</html>", 500),
)
case(
    "a_redirect_of_a_capability",
    UNCAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    Reply(status=302, headers={"location": "https://elsewhere.example/c"}, text=""),
)
case("a_refused_capability", UNCAPABLE, RCS_CAPABILITY, CONFIG, capability(), REFUSED)
case("a_timed_out_capability", UNCAPABLE, RCS_CAPABILITY, CONFIG, capability(), TIMED_OUT)
case(
    "a_capability_lost_midway",
    UNCAPABLE,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    half({"data": {"rcs_enabled": True}}, LOST),
)

UNREAD = "capability fails"
case(
    "capabilities_that_are_null",
    UNREAD,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    answer({"data": None}),
)
case(
    "a_capability_answer_that_is_a_list",
    UNREAD,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    answer([]),
)
case(
    "a_capability_answer_that_is_no_json",
    UNREAD,
    RCS_CAPABILITY,
    CONFIG,
    capability(),
    page("<html>ok</html>", 200),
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
        "a_type_in_lower_case": (
            "A difference to decide: a type other than RCS, in any case, reads as carried "
            "over SMS, with a fallback."
        ),
        "a_number_a_path_reads": (
            "A difference to decide: the number is written into the URL's path as it is, and "
            "httpx resolves its dot segments and reads its query and fragment."
        ),
        "capabilities_that_are_null": (
            "A possible defect: a 2xx answer whose data is null raises AttributeError out of "
            "check_capability, where every refusal answers false."
        ),
        "a_capability_answer_that_is_no_json": (
            "A possible defect: a 2xx answer that is no JSON raises JSONDecodeError out of "
            "check_capability, where every refusal answers false."
        ),
    },
)
