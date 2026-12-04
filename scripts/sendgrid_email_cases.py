"""The cases ``generate_sendgrid_email_cases.py`` runs on RoomKit's Python
SendGrid provider: what it sends of a message to SendGrid's Mail Send API
(``POST /v3/mail/send``, JSON: the recipient, the sender, the subject, the
body as plain text and as HTML, the files attached), what it reads of the answer (the message id
SendGrid names in ``X-Message-Id``), what it refuses before any request, and
the result it gives for a refusal or a failure of the transport.

A request is the content of the event the room delivers, the recipient, and
the sender and subject the channel passes (``None`` where it passes none).
"""

from __future__ import annotations

import json
from typing import Any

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
    page,
    registrar,
)

CASES: list[Case] = []
case = registrar(CASES)

CONFIG = {"api_key": KEY, "from_email": "desk@example.com"}
NAMED = {**CONFIG, "from_name": "The Desk"}


def text(body: str, **fields: Any) -> dict[str, Any]:
    return {"type": "text", "body": body, **fields}


def rich(body: str, **fields: Any) -> dict[str, Any]:
    return {"type": "rich", "body": body, **fields}


def mail(
    content: dict[str, Any] | None = None,
    to: str = "alice@example.com",
    from_: str | None = None,
    subject: str | None = None,
) -> dict[str, Any]:
    """What a channel hands the provider's ``send``."""
    content = content if content is not None else text("Your order has shipped.")
    return {"content": content, "to": to, "from_": from_, "subject": subject}


def accepted(message_id: str | None = "msg-0001", status: int = 202) -> Reply:
    """SendGrid's answer to a message it takes: no body, its id in a header."""
    headers = {"x-message-id": message_id} if message_id is not None else {}
    return Reply(status=status, headers=headers, text="")


def refused(status: int, body: Any) -> Reply:
    """A refusal whose body is JSON, as its text: what the fake serves is the
    bytes the fixture holds."""
    return Reply(status=status, headers={"content-type": "application/json"}, text=json.dumps(body))


def errors(*messages: Any) -> dict[str, Any]:
    return {"errors": [{"message": message, "field": "from", "help": None} for message in messages]}


SENT = "send answer"

# -- A message -----------------------------------------------------------------------

case("a_text_message", SENT, EMAIL_SEND, CONFIG, mail(), accepted())
case("a_subject", SENT, EMAIL_SEND, CONFIG, mail(subject="Your order"), accepted())
case("a_sender_of_the_call", SENT, EMAIL_SEND, CONFIG, mail(from_="sales@example.com"), accepted())
case("an_empty_sender_of_the_call", SENT, EMAIL_SEND, CONFIG, mail(from_=""), accepted())
case("an_empty_subject", SENT, EMAIL_SEND, CONFIG, mail(subject=""), accepted())
case("a_sender_s_name", SENT, EMAIL_SEND, NAMED, mail(), accepted())
case(
    "a_sender_s_name_and_another_sender",
    SENT,
    EMAIL_SEND,
    NAMED,
    mail(from_="sales@example.com"),
    accepted(),
)
case(
    "an_empty_sender_s_name",
    SENT,
    EMAIL_SEND,
    {**CONFIG, "from_name": ""},
    mail(),
    accepted(),
)
case(
    "a_recipient_with_a_display_name",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(to="Alice <Alice@Example.com>"),
    accepted(),
)
case("an_empty_recipient", SENT, EMAIL_SEND, CONFIG, mail(to=""), accepted())
case(
    "text_beyond_ascii",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(text("Votre commande est partie ✓ 📦\nÀ bientôt."), subject="Été « 2026 »"),
    accepted(),
)
case(
    "text_that_looks_like_markup",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(text('<b>5 > 3 & "quoted"</b>\\u0000\t')),
    accepted(),
)

# -- What the body is made of -----------------------------------------------------------

case(
    "an_html_message", SENT, EMAIL_SEND, CONFIG, mail(rich("<p>Hi</p>", format="html")), accepted()
)
case("a_markdown_message", SENT, EMAIL_SEND, CONFIG, mail(rich("**Hi**")), accepted())
case(
    "a_rich_message_and_its_plain_text",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(rich("<p>Hi</p>", format="html", plain_text="Hi")),
    accepted(),
)
case(
    "a_system_message",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail({"type": "system", "body": "The room was closed.", "code": "closed"}),
    accepted(),
)
case(
    "a_template_and_its_body",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail({"type": "template", "template_id": "code", "body": "Your code is 1234."}),
    accepted(),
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
case("an_empty_rich_message", "refused body", EMAIL_SEND, CONFIG, mail(rich("")))
case(
    "a_media",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail({"type": "media", "url": "https://example.com/a.png", "mime_type": "image/png"}),
    accepted(),
)
case(
    "a_composite",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail({"type": "composite", "parts": [text("Look:"), text("here")]}),
    accepted(),
)
case(
    "a_location",
    "refused body",
    EMAIL_SEND,
    CONFIG,
    mail({"type": "location", "latitude": 45.5, "longitude": -73.6}),
)

# -- A media and a composite (RMK-2415) --------------------------------------------------
#
# One email, the parts in order: a link written in the bodies, never fetched;
# a data: URI's bytes attached, a picture among them shown by its cid:.

PNG = "iVBORw0KGgo="  # The PNG signature's eight bytes.
PDF = "JVBERi0xLjc="  # "%PDF-1.7".


def media(url: str, mime_type: str, **fields: Any) -> dict[str, Any]:
    return {"type": "media", "url": url, "mime_type": mime_type, **fields}


def composite(*parts: dict[str, Any]) -> dict[str, Any]:
    return {"type": "composite", "parts": list(parts)}


PICTURE = media("https://cdn.example.com/a.png?w=1&h=2", "image/png")

case(
    "a_linked_picture_and_its_caption",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail({**PICTURE, "caption": "Look <\"here\"> & 'there'\nnow"}),
    accepted(),
)
case(
    "a_linked_picture_and_its_name",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail({**PICTURE, "filename": "a <b>.png"}),
    accepted(),
)
case(
    "a_linked_document",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media("HTTPS://cdn.example.com/report.pdf", "application/pdf", filename="report.pdf")),
    accepted(),
)
case(
    "a_linked_document_without_a_name",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media("https://cdn.example.com/r?a=1&b=2", "application/pdf")),
    accepted(),
)
case(
    "a_picture_as_a_data_uri",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data:image/png;base64,{PNG}", "image/png")),
    accepted(),
)
case(
    "a_picture_as_a_data_uri_with_its_name_and_caption",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data:image/PNG;base64,{PNG}", "image/png", filename="é.png", caption="Vu")),
    accepted(),
)
case(
    "a_document_as_a_data_uri",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data:application/pdf;base64,{PDF}", "application/pdf", caption="Your report")),
    accepted(),
)
case(
    "a_data_uri_without_a_type",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data:;base64,{PDF}", "application/pdf", filename="report.pdf")),
    accepted(),
)
case(
    "a_data_uri_wrapped_and_unpadded",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media("data:image/png;base64,iVBORw0K\n Ggo", "image/png")),
    accepted(),
)
# A type with spaces around it, as the URI writes it: a picture all the
# same, its type sent as written.
case(
    "a_picture_of_a_spaced_type",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media(f"data: image/png ;base64,{PNG}", "image/png")),
    accepted(),
)
# A payload not marked base64 is percent-encoded text (RFC 2397).
case(
    "a_data_uri_of_percent_encoded_text",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media("data:text/plain,hello%20world", "text/plain")),
    accepted(),
)
case(
    "a_data_uri_of_text_that_also_reads_as_base64",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media("data:text/plain,abcd", "text/plain")),
    accepted(),
)
case(
    "a_data_uri_of_plain_text",
    SENT,
    EMAIL_SEND,
    CONFIG,
    mail(media("data:text/plain,hello", "text/plain")),
    accepted(),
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
                media(f"data:image/png;base64,{PNG}", "image/png", filename="c.png"),
                media(f"data:application/pdf;base64,{PDF}", "application/pdf"),
            ),
            rich("<b>Thanks</b>", format="html"),
            {"type": "system", "body": "Sent by the desk."},
            {"type": "template", "template_id": "bye", "body": "Bye"},
            {"type": "template", "template_id": "empty"},
            text(""),
        )
    ),
    accepted(),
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
    accepted(),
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
case(
    "a_data_uri_without_a_payload",
    "refused body",
    EMAIL_SEND,
    CONFIG,
    mail(media("data:image/png;base64,", "image/png")),
)

# -- What SendGrid answers ----------------------------------------------------------------

case("an_answer_without_an_id", SENT, EMAIL_SEND, CONFIG, mail(), accepted(None))
case("an_empty_id", SENT, EMAIL_SEND, CONFIG, mail(), accepted(""))
case(
    "an_answer_of_200", SENT, EMAIL_SEND, CONFIG, mail(), answer({}, 200, **{"x-message-id": "m2"})
)
case("an_answer_with_a_body", SENT, EMAIL_SEND, CONFIG, mail(), page("accepted", 202, "text/plain"))

# -- A refusal ------------------------------------------------------------------------------

REFUSAL = "send refusal"
case(
    "a_refusal_that_names_its_error",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    refused(400, errors("The from address does not match a verified Sender Identity.")),
)
case(
    "a_refusal_of_two_errors",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    refused(400, errors("The subject is required.", "The content is required.")),
)
case("a_refusal_without_errors", REFUSAL, EMAIL_SEND, CONFIG, mail(), refused(400, {"errors": []}))
case(
    "a_refusal_that_repeats_the_key",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    refused(400, errors(f"The key {KEY} is not allowed to send.")),
)
case(
    "a_refusal_after_a_byte_order_mark",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    Reply(
        status=400,
        headers={"content-type": "application/json"},
        text="\ufeff" + json.dumps(errors("The subject is required.")),
    ),
)
case("a_refusal_of_nothing_said", REFUSAL, EMAIL_SEND, CONFIG, mail(), refused(400, {}))
case(
    "a_refusal_whose_error_has_no_message",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    refused(400, {"errors": [{"field": "from"}]}),
)
case(
    "a_refusal_whose_message_is_empty",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    refused(400, errors("")),
)
case(
    "a_refusal_whose_message_is_no_text",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    refused(400, errors(42)),
)
case(
    "a_refusal_whose_message_is_null",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    refused(400, errors(None)),
)
case(
    "a_refusal_whose_errors_are_no_list",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    refused(400, {"errors": "bad"}),
)
case(
    "a_refusal_whose_first_error_is_no_object",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    refused(400, {"errors": ["bad"]}),
)
case("a_refusal_that_is_a_list", REFUSAL, EMAIL_SEND, CONFIG, mail(), refused(400, [1]))
case(
    "a_refusal_that_is_no_json",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    page("Bad Request", 400, "text/plain"),
)
case("an_unknown_key", REFUSAL, EMAIL_SEND, CONFIG, mail(), refused(401, errors("Bad key.")))
case(
    "a_forbidden_sender",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    refused(403, errors("The from address is not verified.")),
)
case("too_many_requests", REFUSAL, EMAIL_SEND, CONFIG, mail(), refused(429, errors("Slow down.")))
case("a_payload_too_large", REFUSAL, EMAIL_SEND, CONFIG, mail(), refused(413, errors("Too large.")))
case("a_server_error", REFUSAL, EMAIL_SEND, CONFIG, mail(), page("<html>oops</html>", 500))
case("a_service_unavailable", REFUSAL, EMAIL_SEND, CONFIG, mail(), page("", 503, "text/plain"))
case(
    "a_redirect",
    REFUSAL,
    EMAIL_SEND,
    CONFIG,
    mail(),
    Reply(status=302, headers={"location": "https://elsewhere.example/send"}, text=""),
)
# -- The transport ---------------------------------------------------------------------------

FAILED = "send transport"
case("refused", FAILED, EMAIL_SEND, CONFIG, mail(), REFUSED)
case("timed_out", FAILED, EMAIL_SEND, CONFIG, mail(), TIMED_OUT)
case("reset", FAILED, EMAIL_SEND, CONFIG, mail(), Reply(failure=RESET))
case(
    "lost_midway",
    FAILED,
    EMAIL_SEND,
    CONFIG,
    mail(),
    Reply(status=202, headers={"content-type": "text/plain"}, chunks=["acc"], cut=LOST),
)
case(
    "timed_out_midway",
    FAILED,
    EMAIL_SEND,
    CONFIG,
    mail(),
    Reply(status=202, headers={"content-type": "text/plain"}, chunks=["acc"], cut=TIMEOUT),
)

# -- The configuration -------------------------------------------------------------------------

CONFIGURED = "send config"
case(
    "another_endpoint",
    CONFIGURED,
    EMAIL_SEND,
    {**CONFIG, "base_url": "https://mail.example.com/v3/mail/send"},
    mail(),
    accepted(),
)
case(
    "an_endpoint_ending_in_a_slash",
    CONFIGURED,
    EMAIL_SEND,
    {**CONFIG, "base_url": "https://mail.example.com/send/"},
    mail(),
    accepted(),
)
case(
    "an_endpoint_with_a_query",
    CONFIGURED,
    EMAIL_SEND,
    {**CONFIG, "base_url": "https://mail.example.com/send?region=eu"},
    mail(),
    accepted(),
)
case(
    "a_local_endpoint",
    CONFIGURED,
    EMAIL_SEND,
    {**CONFIG, "base_url": "http://127.0.0.1:8025/v3/mail/send"},
    mail(),
    accepted(),
)
case(
    "the_configuration_s_timeouts",
    CONFIGURED,
    EMAIL_SEND,
    {**CONFIG, "timeout": 12.5, "connect_timeout": 2},
    mail(),
    accepted(),
)
case(
    "an_endpoint_over_http_elsewhere",
    "refused config",
    EMAIL_SEND,
    {**CONFIG, "base_url": "http://mail.example.com/v3/mail/send"},
    mail(),
)
case(
    "an_endpoint_with_credentials",
    "refused config",
    EMAIL_SEND,
    {**CONFIG, "base_url": "https://user:secret@mail.example.com/send"},
    mail(),
)
case(
    "an_endpoint_without_a_host",
    "refused config",
    EMAIL_SEND,
    {**CONFIG, "base_url": "mail.example.com/send"},
    mail(),
)
