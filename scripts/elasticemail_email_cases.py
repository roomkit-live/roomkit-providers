"""The cases ``generate_elasticemail_email_cases.py`` runs on RoomKit's Python
Elastic Email provider: what it sends of a message to Elastic Email's v2 API
(``POST /v2/email/send``, a form: the key, the sender, the recipient, the
subject, the body as text and as HTML, whether the message is transactional),
what it reads of the answer (``success``, the transaction id, the error), what
it refuses before any request, and the result it gives for a refusal or a
failure of the transport.

A request is written as ``sendgrid_email_cases`` writes one.
"""

from __future__ import annotations

import json
from typing import Any

from sendgrid_email_cases import mail, rich, text
from wire_capture import (
    EMAIL_SEND,
    KEY,
    LOST,
    REFUSED,
    TIMED_OUT,
    TIMEOUT,
    Case,
    Reply,
    answer,
    half,
    page,
    registrar,
)

CASES: list[Case] = []
case = registrar(CASES)

CONFIG = {"api_key": KEY, "from_email": "desk@example.com"}
NAMED = {**CONFIG, "from_name": "The Desk"}


def sent_ok(transaction: Any = "tx-0001", **fields: Any) -> dict[str, Any]:
    """Elastic Email's answer to a message it takes."""
    return {"success": True, "data": {"transactionid": transaction, "messageid": "m-1"}, **fields}


def failed(error: Any = "Not enough credit.") -> dict[str, Any]:
    return {"success": False, "error": error}


SENT = "send answer"

# -- A message -----------------------------------------------------------------------

case("a_text_message", SENT, EMAIL_SEND, CONFIG, mail(), answer(sent_ok()))
case("a_subject", SENT, EMAIL_SEND, CONFIG, mail(subject="Your order"), answer(sent_ok()))
case(
    "a_sender_of_the_call",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(from_="sales@example.com"),
    answer(sent_ok()),
)
case("an_empty_sender_of_the_call", SENT, EMAIL_SEND, CONFIG, mail(from_=""), answer(sent_ok()))
case("a_sender_s_name", SENT, EMAIL_SEND, NAMED, mail(), answer(sent_ok()))
case(
    "an_empty_sender_s_name",
    SENT,
    EMAIL_SEND,
    {**CONFIG, "from_name": ""},
    mail(),
    answer(sent_ok()),
)
case(
    "a_message_not_transactional",
    SENT,
    EMAIL_SEND,
    {**CONFIG, "is_transactional": False},
    mail(),
    answer(sent_ok()),
)
case(
    "a_recipient_with_a_display_name",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(to="Alice <Alice@Example.com>"),
    answer(sent_ok()),
)
case(
    "text_beyond_ascii",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(text("Votre commande est partie ✓ 📦\nÀ bientôt."), subject="Été « 2026 »"),
    answer(sent_ok()),
)
case(
    "text_a_form_escapes",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(text("a+b=c & d%20e ~*'()!;/?:@$,#[]"), subject="1 + 1 = 2"),
    answer(sent_ok()),
)

# -- What the body is made of -----------------------------------------------------------

case(
    "an_html_message",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(rich("<p>Hi</p>", format="html")),
    answer(sent_ok()),
)
case("a_markdown_message", SENT, EMAIL_SEND, CONFIG, mail(rich("**Hi**")), answer(sent_ok()))
case(
    "a_system_message",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail({"type": "system", "body": "The room was closed."}),
    answer(sent_ok()),
)
case(
    "a_template_without_a_body",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail({"type": "template", "template_id": "code"}),
    answer(sent_ok()),
)
case("an_empty_text", "refused body", EMAIL_SEND, CONFIG, mail(text("")))
case(
    "a_media",
    "refused body",
    EMAIL_SEND,
    CONFIG,
    mail({"type": "media", "url": "https://example.com/a.png", "mime_type": "image/png"}),
)

# -- What Elastic Email answers -------------------------------------------------------------

case("an_answer_without_data", SENT, EMAIL_SEND, CONFIG, mail(), answer({"success": True}))
case(
    "an_answer_without_a_transaction",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(),
    answer({"success": True, "data": {}}),
)
case("a_transaction_that_is_no_text", SENT, EMAIL_SEND, CONFIG, mail(), answer(sent_ok(42)))
case("a_transaction_that_is_null", SENT, EMAIL_SEND, CONFIG, mail(), answer(sent_ok(None)))
case("data_that_is_null", SENT, EMAIL_SEND, CONFIG, mail(), answer({"success": True, "data": None}))
case("data_that_is_a_list", SENT, EMAIL_SEND, CONFIG, mail(), answer({"success": True, "data": []}))
case("success_written_as_text", SENT, EMAIL_SEND, CONFIG, mail(), answer({"success": "false"}))
case("success_written_as_a_number", SENT, EMAIL_SEND, CONFIG, mail(), answer({"success": 1}))
case("an_answer_of_201", SENT, EMAIL_SEND, CONFIG, mail(), answer(sent_ok(), 201))

REFUSAL = "send refusal"
case("a_refusal_that_names_its_error", REFUSAL, EMAIL_SEND, CONFIG, mail(), answer(failed()))
case("a_refusal_without_an_error", REFUSAL, EMAIL_SEND, CONFIG, mail(), answer({"success": False}))
case(
    "a_refusal_that_repeats_the_key",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    answer(failed(f"Access denied for key {KEY}.")),
)
case(
    "an_answer_after_a_byte_order_mark",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(),
    Reply(
        status=200,
        headers={"content-type": "application/json"},
        text="\ufeff" + json.dumps(sent_ok()),
    ),
)
case("a_refusal_whose_error_is_empty", REFUSAL, EMAIL_SEND, CONFIG, mail(), answer(failed("")))
case("a_refusal_whose_error_is_null", REFUSAL, EMAIL_SEND, CONFIG, mail(), answer(failed(None)))
case("a_refusal_whose_error_is_no_text", REFUSAL, EMAIL_SEND, CONFIG, mail(), answer(failed(42)))
case("an_answer_without_success", REFUSAL, EMAIL_SEND, CONFIG, mail(), answer({"data": {}}))
case("an_empty_object", REFUSAL, EMAIL_SEND, CONFIG, mail(), answer({}))

FAILS = "send fails"
case("an_answer_that_is_a_list", FAILS, EMAIL_SEND, CONFIG, mail(), answer([]))
case("an_answer_that_is_no_json", FAILS, EMAIL_SEND, CONFIG, mail(), page("OK", 200, "text/plain"))
case("an_empty_answer", FAILS, EMAIL_SEND, CONFIG, mail(), page("", 200, "text/plain"))

STATUS = "send status"
case("a_bad_request", STATUS, EMAIL_SEND, CONFIG, mail(), answer(failed("Bad request."), 400))
case("an_unknown_key", STATUS, EMAIL_SEND, CONFIG, mail(), answer(failed("Bad key."), 401))
case("a_forbidden_sender", STATUS, EMAIL_SEND, CONFIG, mail(), answer(failed("Forbidden."), 403))
case("too_many_requests", STATUS, EMAIL_SEND, CONFIG, mail(), answer(failed("Slow down."), 429))
case("a_server_error", STATUS, EMAIL_SEND, CONFIG, mail(), page("<html>oops</html>", 500))
case(
    "a_redirect",
    STATUS,
    EMAIL_SEND,
    CONFIG,
    mail(),
    Reply(status=301, headers={"location": "https://elsewhere.example/send"}, text=""),
)

# -- The transport ---------------------------------------------------------------------------

FAILED = "send transport"
case("refused", FAILED, EMAIL_SEND, CONFIG, mail(), REFUSED)
case("timed_out", FAILED, EMAIL_SEND, CONFIG, mail(), TIMED_OUT)
case("lost_midway", FAILED, EMAIL_SEND, CONFIG, mail(), half(sent_ok(), LOST))
case("timed_out_midway", FAILED, EMAIL_SEND, CONFIG, mail(), half(sent_ok(), TIMEOUT))

# -- The configuration -------------------------------------------------------------------------

CONFIGURED = "send config"
case(
    "another_endpoint",
    CONFIGURED,
    EMAIL_SEND,
    {**CONFIG, "base_url": "https://mail.example.com/v2/email/send"},
    mail(),
    answer(sent_ok()),
)
case(
    "an_endpoint_ending_in_a_slash",
    CONFIGURED,
    EMAIL_SEND,
    {**CONFIG, "base_url": "https://mail.example.com/send/"},
    mail(),
    answer(sent_ok()),
)
case(
    "a_local_endpoint",
    CONFIGURED,
    EMAIL_SEND,
    {**CONFIG, "base_url": "http://localhost:8025/v2/email/send"},
    mail(),
    answer(sent_ok()),
)
case(
    "the_configuration_s_timeouts",
    CONFIGURED,
    EMAIL_SEND,
    {**CONFIG, "timeout": 12.5, "connect_timeout": 2},
    mail(),
    answer(sent_ok()),
)
case(
    "an_endpoint_over_http_elsewhere",
    "refused config",
    EMAIL_SEND,
    {**CONFIG, "base_url": "http://mail.example.com/v2/email/send"},
    mail(),
)
case(
    "an_endpoint_with_credentials",
    "refused config",
    EMAIL_SEND,
    {**CONFIG, "base_url": "https://user:secret@mail.example.com/send"},
    mail(),
)
