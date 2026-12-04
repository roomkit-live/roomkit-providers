"""The cases ``generate_elasticemail_email_cases.py`` runs on RoomKit's Python
Elastic Email provider: what it sends of a message to Elastic Email's v2 API
(``POST /v2/email/send``, a form: the key, the sender, the recipient, the
subject, the body as text and as HTML, whether the message is transactional;
``multipart/form-data`` with the files attached), what it reads of the
answer (``success``, the transaction id, the error), what it refuses before
any request, and the result it gives for a refusal or a failure of the
transport.

A request is written as ``sendgrid_email_cases`` writes one.
"""

from __future__ import annotations

import json
from typing import Any

from sendgrid_email_cases import PDF, PICTURE, PNG, composite, mail, media, rich, text
from wire_capture import (
    EMAIL_SEND,
    KEY,
    LOST,
    REFUSED,
    RESET,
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
    "a_rich_message_and_its_plain_text",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(rich("<p>Hi</p>", format="html", plain_text="Hi")),
    answer(sent_ok()),
)
case(
    "a_system_message",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail({"type": "system", "body": "The room was closed."}),
    answer(sent_ok()),
)
# A part without text is left out, as every transport leaves it (RMK-2415).
case(
    "a_template_without_a_body",
    "refused body",
    EMAIL_SEND,
    CONFIG,
    mail({"type": "template", "template_id": "code"}),
)
case("an_empty_text", "refused body", EMAIL_SEND, CONFIG, mail(text("")))
case(
    "a_media",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail({"type": "media", "url": "https://example.com/a.png", "mime_type": "image/png"}),
    answer(sent_ok()),
)

# -- A media and a composite (RMK-2415) --------------------------------------------------
#
# One email, the parts in order, as SendGrid's: a link written in the bodies,
# never fetched; a data: URI's bytes attached as a file of a multipart form, a
# picture among them as any other file, shown in no body.

case(
    "a_linked_picture_and_its_caption",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail({**PICTURE, "caption": "Look <\"here\"> & 'there'\nnow"}),
    answer(sent_ok()),
)
case(
    "a_linked_document",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media("HTTPS://cdn.example.com/report.pdf", "application/pdf", filename="report.pdf")),
    answer(sent_ok()),
)
case(
    "a_picture_as_a_data_uri",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data:image/png;base64,{PNG}", "image/png")),
    answer(sent_ok()),
)
case(
    "a_picture_as_a_data_uri_with_its_name_and_caption",
    SENT,
    EMAIL_SEND,
    NAMED,
    mail(
        media(f"data:image/PNG;base64,{PNG}", "image/png", filename="é.png", caption="Vu"),
        subject="Photos",
    ),
    answer(sent_ok()),
)
case(
    "a_document_as_a_data_uri",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data:application/pdf;base64,{PDF}", "application/pdf", caption="Your report")),
    answer(sent_ok()),
)
case(
    "a_data_uri_without_a_type",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data:;base64,{PDF}", "application/pdf", filename="report.pdf")),
    answer(sent_ok()),
)
# A type with spaces around it, as the URI writes it: sent as written in its
# part's header, whose value a reader takes without the spaces around it.
case(
    "a_picture_of_a_spaced_type",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data: image/png ;base64,{PNG}", "image/png")),
    answer(sent_ok()),
)
# A payload not marked base64 is percent-encoded text (RFC 2397).
case(
    "a_data_uri_of_percent_encoded_text",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media("data:text/plain,hello%20world", "text/plain")),
    answer(sent_ok()),
)
case(
    "a_data_uri_of_text_that_also_reads_as_base64",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media("data:text/plain,abcd", "text/plain")),
    answer(sent_ok()),
)
case(
    "a_data_uri_of_plain_text",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media("data:text/plain,hello", "text/plain")),
    answer(sent_ok()),
)
case(
    "a_file_whose_name_needs_quoting",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data:text/plain;base64,{PDF}", "text/plain", filename='a "b"\\c\t.txt')),
    answer(sent_ok()),
)
case(
    "a_composite_in_order",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(
        composite(
            text("Here it is:\nall of it"),
            media(f"data:image/png;base64,{PNG}", "image/png"),
            {"type": "tool_call", "tool_name": "lookup", "tool_id": "t1"},
            composite(
                {**PICTURE, "filename": "b.png"},
                media(f"data:application/pdf;base64,{PDF}", "application/pdf"),
            ),
            rich("<b>Thanks</b>", format="html"),
            {"type": "template", "template_id": "bye", "body": "Bye"},
        )
    ),
    answer(sent_ok()),
)
case(
    "a_composite_of_a_rich_message_and_a_document",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(
        composite(
            rich("<p>Hi</p>", format="html", plain_text="Hi"),
            media(f"data:application/pdf;base64,{PDF}", "application/pdf"),
        )
    ),
    answer(sent_ok()),
)
case(
    "a_composite_of_texts_and_a_document",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(
        composite(
            text("Look:"),
            media(f"data:application/pdf;base64,{PDF}", "application/pdf", filename="r.pdf"),
            text("here"),
        )
    ),
    answer(sent_ok()),
)
case(
    "a_composite_of_nothing_to_send",
    "refused body",
    EMAIL_SEND,
    CONFIG,
    mail(composite({"type": "tool_call", "tool_name": "t", "tool_id": "1"}, text(""))),
)
# A reference (RFC 6.4) only the application resolves.
case(
    "a_reference",
    "refused body",
    EMAIL_SEND,
    CONFIG,
    mail(composite(text("Here it is"), media("media-store://pictures/0", "image/png"))),
)
case(
    "a_data_uri_that_does_not_decode",
    "refused body",
    EMAIL_SEND,
    CONFIG,
    mail(composite(text("Here it is"), media("data:image/png;base64,@@", "image/png"))),
)
# A media type no form part's header can hold.
case(
    "a_control_character_in_the_uri_s_type",
    "refused body",
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data:image/png\x01;base64,{PNG}", "image/png")),
)
case(
    "a_control_character_in_the_declared_type",
    "refused body",
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data:;base64,{PNG}", "image/png\x7f")),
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
case("reset", FAILED, EMAIL_SEND, CONFIG, mail(), Reply(failure=RESET))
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
