"""The send cases ``generate_messenger_cases.py`` runs on RoomKit's Python
Facebook Messenger provider: what it sends of a message to the Send API
(``POST <base>/<version>/me/messages``, JSON, the page access token as a
bearer: the recipient, the messaging type and the text), what it reads of
the answer (``message_id``), what it refuses before any request, and the
result it gives for a refusal, read as the Graph API words its error, or a
failure of the transport.

A request is the content of the event the room delivers and the recipient.
"""

from __future__ import annotations

import json
from typing import Any

from sms_capture import composite, media, rich, text
from wire_capture import (
    KEY,
    LOST,
    MESSENGER_SEND,
    REFUSED,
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

TO = "4815162342"
CONFIG = {"page_access_token": KEY, "app_secret": "placeholder-not-a-secret"}


def message(content: dict[str, Any] | None = None, to: str = TO) -> dict[str, Any]:
    """What a channel hands the provider's ``send``."""
    content = content if content is not None else text("Your order has shipped.")
    return {"content": content, "to": to}


def taken(message_id: Any = "m_0001", **fields: Any) -> Reply:
    """The Send API's answer to a message it takes."""
    return answer({"recipient_id": TO, "message_id": message_id, **fields})


def refused(status: int, body: Any) -> Reply:
    """A refusal whose body is JSON, as its text."""
    return Reply(status=status, headers={"content-type": "application/json"}, text=json.dumps(body))


def graph_error(code: Any = 100, words: Any = "Invalid parameter", **more: Any) -> dict[str, Any]:
    return {
        "error": {
            "message": words,
            "type": "OAuthException",
            "code": code,
            "fbtrace_id": "A1b2C3",
            **more,
        }
    }


SENT = "send answer"

# -- A message -----------------------------------------------------------------------

case("a_text_message", SENT, MESSENGER_SEND, CONFIG, message(), taken())
case("an_empty_recipient", SENT, MESSENGER_SEND, CONFIG, message(to=""), taken())
case("a_recipient_with_spaces", SENT, MESSENGER_SEND, CONFIG, message(to=" 48 15 "), taken())
case(
    "text_beyond_ascii",
    SENT,
    MESSENGER_SEND,
    CONFIG,
    message(text("Votre commande est partie ✓ 📦\nÀ bientôt.")),
    taken(),
)
case("a_long_text", SENT, MESSENGER_SEND, CONFIG, message(text("x" * 2500)), taken())

# -- What the body is made of -----------------------------------------------------------

BODY = "send body"
case(
    "a_rich_message",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(rich("<p>Hi</p>", format="html")),
    taken(),
)
case(
    "a_rich_message_and_its_plain_text",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(rich("**Hi**", plain_text="Hi")),
    taken(),
)
case(
    "a_system_message",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message({"type": "system", "body": "The room was closed.", "code": "closed"}),
    taken(),
)
case(
    "a_template_and_its_body",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message({"type": "template", "template_id": "code", "body": "Your code is 1234."}),
    taken(),
)
NOTHING_TO_SEND = {
    "an_empty_text": text(""),
    "a_template_without_a_body": {"type": "template", "template_id": "code"},
    "a_picture": media("https://cdn.example.com/p/0.jpg"),
    "a_picture_and_its_caption": media("https://cdn.example.com/p/0.jpg", caption="Look"),
    "a_composite_of_texts": composite(text("Hello"), text("there")),
    "a_location": {"type": "location", "latitude": 45.5, "longitude": -73.6},
}
for name, content in NOTHING_TO_SEND.items():
    case(name, "refused body", MESSENGER_SEND, CONFIG, message(content))

# -- What the Send API answers --------------------------------------------------------------

case("an_answer_without_a_message_id", SENT, MESSENGER_SEND, CONFIG, message(), answer({}))
case("a_message_id_that_is_null", SENT, MESSENGER_SEND, CONFIG, message(), taken(None))
case("an_answer_of_201", SENT, MESSENGER_SEND, CONFIG, message(), answer({"message_id": "m"}, 201))

FAILS = "send fails"
case("a_message_id_that_is_no_text", FAILS, MESSENGER_SEND, CONFIG, message(), taken(42))
case("an_answer_that_is_a_list", FAILS, MESSENGER_SEND, CONFIG, message(), answer([]))
case(
    "an_answer_that_is_no_json",
    FAILS,
    MESSENGER_SEND,
    CONFIG,
    message(),
    page("<html>ok</html>", 200),
)
case("an_empty_answer", FAILS, MESSENGER_SEND, CONFIG, message(), page("", 200, "text/plain"))

# -- A refusal ------------------------------------------------------------------------------

REFUSAL = "send refusal"
case(
    "a_refusal_that_names_its_error",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, graph_error()),
)
case(
    "an_expired_token",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(401, graph_error(190, "Error validating access token")),
)
case(
    "a_user_who_cannot_be_reached",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, graph_error(551, "This person isn't available right now.")),
)
case(
    "too_many_calls",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(429, graph_error(613, "Calls to this api have exceeded the rate limit.")),
)
case(
    "an_error_without_a_code",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(403, {"error": {"message": "Forbidden."}}),
)
case(
    "an_error_without_a_message",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, {"error": {"code": 100}}),
)
case(
    "an_error_whose_code_is_null",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, graph_error(None, None)),
)
case(
    "an_error_whose_code_is_text",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, graph_error("100", "Invalid")),
)
case(
    "a_body_without_an_error",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, {"message": "no error member"}),
)
case(
    "an_error_that_is_no_object",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, {"error": "bad"}),
)
case(
    "an_error_that_is_null",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, {"error": None}),
)
case("a_refusal_that_is_a_list", REFUSAL, MESSENGER_SEND, CONFIG, message(), refused(400, [1]))
case(
    "a_refusal_that_is_no_json",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    page("Bad Request", 400, "text/plain"),
)
case(
    "a_refusal_that_repeats_the_token",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, graph_error(190, f"The token {KEY} is invalid.")),
)
case("a_server_error", REFUSAL, MESSENGER_SEND, CONFIG, message(), page("<html>oops</html>", 500))
case(
    "a_redirect",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    Reply(status=302, headers={"location": "https://elsewhere.example/send"}, text=""),
)

# -- The transport ---------------------------------------------------------------------------

FAILED = "send transport"
case("refused", FAILED, MESSENGER_SEND, CONFIG, message(), REFUSED)
case("timed_out", FAILED, MESSENGER_SEND, CONFIG, message(), TIMED_OUT)
case("lost_midway", FAILED, MESSENGER_SEND, CONFIG, message(), half({"message_id": "m"}, LOST))
case(
    "timed_out_midway",
    FAILED,
    MESSENGER_SEND,
    CONFIG,
    message(),
    half({"message_id": "m"}, TIMEOUT),
)

# -- The configuration -------------------------------------------------------------------------

CONFIGURED = "send config"
case(
    "another_api_version",
    CONFIGURED,
    MESSENGER_SEND,
    {**CONFIG, "api_version": "v19.0"},
    message(),
    taken(),
)
case(
    "another_host",
    CONFIGURED,
    MESSENGER_SEND,
    {**CONFIG, "api_base_url": "https://graph.example.com"},
    message(),
    taken(),
)
case(
    "a_host_ending_in_a_slash",
    CONFIGURED,
    MESSENGER_SEND,
    {**CONFIG, "api_base_url": "https://graph.example.com/base/"},
    message(),
    taken(),
)
case(
    "a_local_host",
    CONFIGURED,
    MESSENGER_SEND,
    {**CONFIG, "api_base_url": "http://127.0.0.1:8099"},
    message(),
    taken(),
)
case(
    "the_configuration_s_timeouts",
    CONFIGURED,
    MESSENGER_SEND,
    {**CONFIG, "timeout": 12.5, "connect_timeout": 2},
    message(),
    taken(),
)
case(
    "no_app_secret",
    CONFIGURED,
    MESSENGER_SEND,
    {"page_access_token": KEY},
    message(),
    taken(),
)
REFUSED_CONFIG = "refused config"
case(
    "a_host_over_http_elsewhere",
    REFUSED_CONFIG,
    MESSENGER_SEND,
    {**CONFIG, "api_base_url": "http://graph.example.com"},
    message(),
)
case(
    "a_host_with_credentials",
    REFUSED_CONFIG,
    MESSENGER_SEND,
    {**CONFIG, "api_base_url": "https://user:secret@graph.example.com"},
    message(),
)
case(
    "a_host_without_a_scheme",
    REFUSED_CONFIG,
    MESSENGER_SEND,
    {**CONFIG, "api_base_url": "graph.example.com"},
    message(),
)
case(
    "a_configuration_without_a_token",
    REFUSED_CONFIG,
    MESSENGER_SEND,
    {"app_secret": "placeholder-not-a-secret"},
    message(),
)

annotate(
    CASES,
    "questioned",
    {
        "a_message_id_that_is_no_text": (
            "A possible defect: a 2xx answer whose message_id is a number raises pydantic's "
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
        "a_refusal_that_repeats_the_token": (
            "A possible defect: a refusal's message is copied into the result's metadata as "
            "the Graph API wrote it, the page access token included."
        ),
        "a_picture": (
            "A difference to decide: a picture, captioned or not, is no message to send: the "
            "provider sends a content's body alone."
        ),
        "a_composite_of_texts": (
            "A difference to decide: a composite has no body, so its texts are not sent."
        ),
        "an_expired_token": (
            "A difference to decide: a 401 and a 429 read as the Graph API's code, where "
            "RoomKit's other providers say auth_error and rate_limit."
        ),
    },
)
