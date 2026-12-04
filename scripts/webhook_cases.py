"""The send cases ``generate_webhook_cases.py`` runs on RoomKit's Python
webhook provider, ``WebhookHTTPProvider``: what it posts of an event to the
URL it is configured with (``json.dumps`` of RoomKit's envelope: the
recipient, the channel, the room, the text and the event's metadata), the
headers it sends (``Content-Type``, the configured ones, and the HMAC-SHA256
of the body as ``X-RoomKit-Signature`` when a secret is set), what it reads
of the answer (``message_id``), what it refuses before any request, and the
result it gives for a refusal, or a failure of the transport.

A request is the content and the metadata of the event the room delivers,
and the recipient.
"""

from __future__ import annotations

import json
from typing import Any

from sms_capture import composite, media, rich, text
from wire_capture import (
    KEY,
    LOST,
    REFUSED,
    RESET,
    TIMED_OUT,
    TIMEOUT,
    WEBHOOK_SEND,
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

# A public name the capture's resolver answers with a public address
# (generate_webhook_cases.ANSWERS), as every other name of the table.
URL = "https://hooks.example.com/roomkit"
SECRET = "placeholder-not-a-secret"
CONFIG: dict[str, Any] = {"webhook_url": URL}
SIGNED: dict[str, Any] = {**CONFIG, "secret": SECRET}
TO = "user-1"


def message(
    content: dict[str, Any] | None = None,
    to: str = TO,
    metadata: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """What a channel hands the provider's ``send``: the event's content and
    metadata, and the recipient."""
    content = content if content is not None else text("Your order has shipped.")
    return {"content": content, "to": to, "metadata": metadata or {}}


def taken(message_id: Any = "msg-0001", **fields: Any) -> Reply:
    """The webhook's answer to a message it takes."""
    return answer({"message_id": message_id, **fields})


def json_text(text: str, status: int = 200) -> Reply:
    """An answer of ``text`` said to be JSON, written as it is."""
    return Reply(status=status, headers={"content-type": "application/json"}, text=text)


def refused(status: int, body: Any) -> Reply:
    """A refusal whose body is JSON, as its text."""
    return json_text(json.dumps(body), status)


SENT = "send answer"

# -- A message ---------------------------------------------------------------------------

case("a_text_message", SENT, WEBHOOK_SEND, CONFIG, message(), taken())
case("an_empty_recipient", SENT, WEBHOOK_SEND, CONFIG, message(to=""), taken())
case("a_recipient_with_spaces", SENT, WEBHOOK_SEND, CONFIG, message(to=" user 1 "), taken())
case(
    "text_beyond_ascii",
    SENT,
    WEBHOOK_SEND,
    SIGNED,
    message(text("Votre commande est partie ✓ 📦\nÀ bientôt.")),
    taken(),
)
case(
    "text_with_escapes",
    SENT,
    WEBHOOK_SEND,
    SIGNED,
    message(text('Quote " backslash \\ tab \t bell \u0007 delete \u007f </script>')),
    taken(),
)
case("a_long_text", SENT, WEBHOOK_SEND, SIGNED, message(text("x" * 5000)), taken())

# -- The event's metadata ----------------------------------------------------------------

METADATA = "send metadata"
case(
    "metadata_of_every_json_kind",
    METADATA,
    WEBHOOK_SEND,
    SIGNED,
    message(
        metadata={
            "order": 7,
            "tags": ["a", "b"],
            "nested": {"empty": {}, "none": None, "yes": True, "no": False},
        }
    ),
    taken(),
)
case(
    "metadata_with_numbers",
    METADATA,
    WEBHOOK_SEND,
    SIGNED,
    message(
        metadata={
            "tenth": 0.1,
            "big": 1e16,
            "small": 1e-7,
            "whole": 2.0,
            "negative_zero": -0.0,
            "huge": 12345678901234567890,
            "third": 1 / 3,
        }
    ),
    taken(),
)
case(
    "metadata_beyond_ascii",
    METADATA,
    WEBHOOK_SEND,
    SIGNED,
    message(metadata={"clé": "été", "emoji": "📦", "line": "a b"}),
    taken(),
)
case(
    "metadata_in_its_order",
    METADATA,
    WEBHOOK_SEND,
    SIGNED,
    message(metadata={"z": 1, "a": 2, "m": 3}),
    taken(),
)

# -- What the body is made of ------------------------------------------------------------

BODY = "send body"
case(
    "a_rich_message", BODY, WEBHOOK_SEND, CONFIG, message(rich("<p>Hi</p>", format="html")), taken()
)
case(
    "a_rich_message_and_its_plain_text",
    BODY,
    WEBHOOK_SEND,
    CONFIG,
    message(rich("**Hi**", plain_text="Hi")),
    taken(),
)
case(
    "a_system_message",
    BODY,
    WEBHOOK_SEND,
    CONFIG,
    message({"type": "system", "body": "The room was closed.", "code": "closed"}),
    taken(),
)
case(
    "a_template_and_its_body",
    BODY,
    WEBHOOK_SEND,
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
    case(name, "refused body", WEBHOOK_SEND, SIGNED, message(content))

# -- The headers -------------------------------------------------------------------------

HEADERS = "send headers"
case("no_secret_no_signature", HEADERS, WEBHOOK_SEND, CONFIG, message(), taken())
case("a_secret_signs_the_body", HEADERS, WEBHOOK_SEND, SIGNED, message(), taken())
case(
    "a_secret_beyond_ascii",
    HEADERS,
    WEBHOOK_SEND,
    {**CONFIG, "secret": "clé-secrète"},
    message(),
    taken(),
)
case("an_empty_secret", HEADERS, WEBHOOK_SEND, {**CONFIG, "secret": ""}, message(), taken())
case(
    "configured_headers",
    HEADERS,
    WEBHOOK_SEND,
    {**SIGNED, "headers": {"Authorization": f"Bearer {KEY}", "X-Tenant": "acme"}},
    message(),
    taken(),
)
case(
    "a_configured_content_type",
    HEADERS,
    WEBHOOK_SEND,
    {**CONFIG, "headers": {"Content-Type": "application/vnd.roomkit+json"}},
    message(),
    taken(),
)
case(
    "a_configured_content_type_in_lower_case",
    HEADERS,
    WEBHOOK_SEND,
    {**CONFIG, "headers": {"content-type": "text/plain"}},
    message(),
    taken(),
)
case(
    "a_configured_header_beyond_ascii",
    HEADERS,
    WEBHOOK_SEND,
    {**CONFIG, "headers": {"X-Team": "café"}},
    message(),
)
case(
    "a_configured_signature",
    HEADERS,
    WEBHOOK_SEND,
    {**SIGNED, "headers": {"X-RoomKit-Signature": "set-by-the-config"}},
    message(),
    taken(),
)

# -- What the webhook answers ------------------------------------------------------------

ANSWERS = "send answer"
case("an_answer_without_a_message_id", ANSWERS, WEBHOOK_SEND, CONFIG, message(), answer({}))
case("a_message_id_that_is_null", ANSWERS, WEBHOOK_SEND, CONFIG, message(), taken(None))
case("a_message_id_that_is_a_number", ANSWERS, WEBHOOK_SEND, CONFIG, message(), taken(42))
case("a_message_id_that_is_a_float", ANSWERS, WEBHOOK_SEND, CONFIG, message(), taken(4.5))
case(
    "a_message_id_that_is_a_large_float",
    ANSWERS,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    taken(1e16),
)
case(
    "a_message_id_beyond_64_bits",
    ANSWERS,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    json_text('{"message_id": 123456789012345678901234567890}'),
)
case("a_message_id_that_is_true", ANSWERS, WEBHOOK_SEND, CONFIG, message(), taken(True))
case(
    "a_message_id_that_is_an_object",
    ANSWERS,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    taken({"id": "msg-0001"}),
)
case("a_message_id_that_is_a_list", ANSWERS, WEBHOOK_SEND, CONFIG, message(), taken(["m"]))
case(
    "a_message_id_that_is_nan",
    ANSWERS,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    json_text('{"message_id": NaN}'),
)
case(
    "nan_elsewhere_in_the_answer",
    ANSWERS,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    json_text('{"message_id": "msg-0001", "score": NaN}'),
)
case("an_answer_that_is_a_list", ANSWERS, WEBHOOK_SEND, CONFIG, message(), answer([1, 2]))
case("an_answer_that_is_a_text", ANSWERS, WEBHOOK_SEND, CONFIG, message(), answer("ok"))
case("an_answer_that_is_a_number", ANSWERS, WEBHOOK_SEND, CONFIG, message(), answer(7))
case(
    "an_answer_that_is_no_json",
    ANSWERS,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    page("done", 200, "text/plain"),
)
case("an_empty_answer", ANSWERS, WEBHOOK_SEND, CONFIG, message(), page("", 200, "text/plain"))
case(
    "json_said_to_be_text",
    ANSWERS,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    page('{"message_id": "msg-0001"}', 200, "text/plain"),
)
case(
    "an_answer_of_201",
    ANSWERS,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    answer({"message_id": "m"}, 201),
)
case("an_answer_of_204", ANSWERS, WEBHOOK_SEND, CONFIG, message(), page("", 204, "text/plain"))

# -- A refusal ---------------------------------------------------------------------------

REFUSAL = "send refusal"
case(
    "a_bad_request",
    REFUSAL,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    refused(400, {"error": "bad payload"}),
)
case(
    "a_bad_request_that_is_no_json",
    REFUSAL,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    page("Bad Request", 400, "text/plain"),
)
case("unauthorized", REFUSAL, WEBHOOK_SEND, SIGNED, message(), refused(401, {"error": "no"}))
case("forbidden", REFUSAL, WEBHOOK_SEND, CONFIG, message(), refused(403, {"error": "no"}))
case("not_found", REFUSAL, WEBHOOK_SEND, CONFIG, message(), page("Not Found", 404, "text/plain"))
case(
    "too_many_requests",
    REFUSAL,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    Reply(status=429, headers={"content-type": "text/plain", "retry-after": "30"}, text="slow"),
)
case("a_server_error", REFUSAL, WEBHOOK_SEND, CONFIG, message(), page("<html>oops</html>", 500))
case("unavailable", REFUSAL, WEBHOOK_SEND, CONFIG, message(), page("down", 503, "text/plain"))
case(
    "a_redirect",
    REFUSAL,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    Reply(status=302, headers={"location": "https://elsewhere.example/hook"}, text=""),
)

# -- The transport -----------------------------------------------------------------------

FAILED = "send transport"
case("refused", FAILED, WEBHOOK_SEND, CONFIG, message(), REFUSED)
case("timed_out", FAILED, WEBHOOK_SEND, CONFIG, message(), TIMED_OUT)
case("reset", FAILED, WEBHOOK_SEND, CONFIG, message(), Reply(failure=RESET))
case("lost_midway", FAILED, WEBHOOK_SEND, CONFIG, message(), half({"message_id": "m"}, LOST))
case(
    "timed_out_midway",
    FAILED,
    WEBHOOK_SEND,
    CONFIG,
    message(),
    half({"message_id": "m"}, TIMEOUT),
)

# -- The configuration -------------------------------------------------------------------

CONFIGURED = "send config"
case(
    "the_configuration_s_timeouts",
    CONFIGURED,
    WEBHOOK_SEND,
    {**CONFIG, "timeout": 12.5, "connect_timeout": 2},
    message(),
    taken(),
)
case(
    "a_url_with_a_query_and_a_port",
    CONFIGURED,
    WEBHOOK_SEND,
    {"webhook_url": "https://hooks.example.com:8443/in?team=a&b=%20c"},
    message(),
    taken(),
)
case(
    "a_url_over_plain_http",
    CONFIGURED,
    WEBHOOK_SEND,
    {"webhook_url": "http://hooks.example.com/roomkit"},
    message(),
    taken(),
)
case(
    "a_public_address",
    CONFIGURED,
    WEBHOOK_SEND,
    {"webhook_url": "https://93.184.216.34/roomkit"},
    message(),
    taken(),
)
REFUSED_CONFIG = "refused config"
REFUSED_URLS = {
    "a_loopback_address": "http://127.0.0.1:8080/hook",
    "localhost": "https://localhost/hook",
    "a_name_inside_the_network": "https://inside.example/hook",
    "a_name_with_no_address": "https://nowhere.example/hook",
    "another_scheme": "ftp://hooks.example.com/hook",
    "no_scheme": "hooks.example.com/hook",
}
for name, url in REFUSED_URLS.items():
    case(name, REFUSED_CONFIG, WEBHOOK_SEND, {"webhook_url": url}, message())
case("a_configuration_without_a_url", REFUSED_CONFIG, WEBHOOK_SEND, {}, message())

annotate(
    CASES,
    "questioned",
    {
        "a_configured_content_type_in_lower_case": (
            "A possible defect: a configured header that differs from the provider's own by "
            "its case alone is sent beside it, so the request carries two content types."
        ),
    },
)
