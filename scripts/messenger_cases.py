"""The send cases ``generate_messenger_cases.py`` runs on RoomKit's Python
Facebook Messenger provider: what it sends of a message to the Send API
(``POST <base>/<version>/me/messages``, JSON, the page access token as a
bearer: the recipient, the messaging type and the text or the attachment;
a form whose ``filedata`` is the file of a ``data:`` URI), what it reads of
the answer (``message_id``), what it refuses before any request, and the
result it gives for a refusal, read as the Graph API words its error, or a
failure of the transport.

A request is the content of the event the room delivers and the recipient.
"""

from __future__ import annotations

import base64
import json
from typing import Any

from sms_capture import composite, media, rich, text
from wire_capture import (
    KEY,
    LOST,
    MESSENGER_SEND,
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
LOCATION = {"type": "location", "latitude": 45.5, "longitude": -73.6}
NOTHING_TO_SEND = {
    "an_empty_text": text(""),
    "a_template_without_a_body": {"type": "template", "template_id": "code"},
    "a_location": LOCATION,
    "a_composite_with_nothing_to_send": composite(text(""), LOCATION),
}
for name, content in NOTHING_TO_SEND.items():
    case(name, "refused body", MESSENGER_SEND, CONFIG, message(content))

# -- A media ----------------------------------------------------------------------------
# A Send API message carries a text or an attachment, never both: a media is an
# attachment of the type its MIME type names (image, video, audio, else file),
# linked by its URL; its caption is the text message after it; a composite is
# sent part by part, in order. The result names the first message.

PICTURE = "https://cdn.example.com/p/0.jpg"
MEDIA = {
    "a_picture": media(PICTURE),
    "a_video_by_its_media_type": media("https://cdn.example.com/v/0.mp4", "video/mp4"),
    "an_audio_file": media("https://cdn.example.com/a/0.mp3", "audio/mpeg"),
    "a_document": media(
        "https://cdn.example.com/f/invoice.pdf", "application/pdf", filename="invoice.pdf"
    ),
    "a_media_type_in_capitals_with_parameters": media(PICTURE, "Image/JPEG; q=1"),
    "a_media_type_without_a_subtype": media(PICTURE, "image"),
    "a_media_type_after_a_space_in_capitals": media(PICTURE, " Image/png"),
    "a_picture_with_an_empty_caption": media(PICTURE, caption=""),
}
for name, content in MEDIA.items():
    case(name, BODY, MESSENGER_SEND, CONFIG, message(content), taken())
case(
    "a_picture_and_its_caption",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(media(PICTURE, caption="Look")),
    taken("m_0001"),
    taken("m_0002"),
)
case(
    "a_composite_of_texts",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(composite(text("Hello"), text("there"))),
    taken("m_0001"),
    taken("m_0002"),
)
case(
    "a_composite_of_a_text_and_a_picture_and_its_caption",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(composite(text("Here it is"), media(PICTURE, caption="Look"))),
    taken("m_0001"),
    taken("m_0002"),
    taken("m_0003"),
)
case(
    "a_composite_within_a_composite",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(composite(composite(text("Hello"), LOCATION), media(PICTURE))),
    taken("m_0001"),
    taken("m_0002"),
)
case(
    "a_first_message_without_an_id",
    SENT,
    MESSENGER_SEND,
    CONFIG,
    message(media(PICTURE, caption="Look")),
    taken(None),
    taken("m_0002"),
)
case(
    "a_first_message_whose_id_is_empty",
    SENT,
    MESSENGER_SEND,
    CONFIG,
    message(media(PICTURE, caption="Look")),
    taken(""),
    taken("m_0002"),
)
case(
    "a_caption_refused_after_its_picture",
    "send refusal",
    MESSENGER_SEND,
    CONFIG,
    message(composite(media(PICTURE, caption="Look"), text("And more"))),
    taken(),
    refused(400, graph_error()),
)
case(
    "a_picture_refused",
    "send refusal",
    MESSENGER_SEND,
    CONFIG,
    message(media(PICTURE, caption="Look")),
    refused(400, graph_error(100, "Invalid URL")),
)

# A data: URI is no URL the Send API fetches: its bytes are uploaded with the
# message, as the form's filedata, under the media's file name or
# attachment.<subtype>; the form's fields are the recipient, the messaging type
# and the message, as JSON texts; a URI that names no media type is uploaded as
# the media's. A URI that does not decode is invalid_media, before any request.
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
)
PDF = b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n"


def data_uri(data: bytes, mime_type: str) -> str:
    return f"data:{mime_type};base64,{base64.b64encode(data).decode('ascii')}"


case(
    "a_picture_as_a_data_uri",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(media(data_uri(PNG, "image/png"), "image/png")),
    taken(),
)
case(
    "a_document_as_a_data_uri_with_its_name_and_caption",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(
        media(
            data_uri(PDF, "application/pdf"),
            "application/pdf",
            filename="invoice.pdf",
            caption="Your invoice",
        )
    ),
    taken("m_0001"),
    taken("m_0002"),
)
case(
    "a_data_uri_without_a_media_type",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(media("data:;base64," + base64.b64encode(PNG).decode("ascii"), "image/png")),
    taken(),
)
case(
    "a_document_as_a_data_uri_without_a_media_type",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(media("data:;base64," + base64.b64encode(PDF).decode("ascii"), "application/pdf")),
    taken(),
)
# A URI its header does not mark ;base64 holds percent-encoded text (RFC
# 2397), uploaded as its bytes, as parse_data_uri reads it (RMK-2407).
case(
    "a_data_uri_of_percent_encoded_text",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(
        media(
            "data:text/plain;charset=utf-8,caf%C3%A9%20au%20lait",
            "text/plain",
            filename="note.txt",
        )
    ),
    taken(),
)
case(
    "a_data_uri_of_text_that_reads_as_base64",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(media("data:text/plain,abcd", "text/plain")),
    taken(),
)
case(
    "a_data_uri_of_plain_text",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(media("data:text/plain,hello", "text/plain")),
    taken(),
)
case(
    "an_upload_to_a_recipient_beyond_ascii",
    SENT,
    MESSENGER_SEND,
    CONFIG,
    message(media(data_uri(PNG, "image/png"), "image/png"), to="48é15😀"),
    taken(),
)
case(
    "a_data_uri_that_does_not_decode",
    "refused body",
    MESSENGER_SEND,
    CONFIG,
    message(media("data:image/png;base64,@@", "image/png")),
)
case(
    "a_composite_whose_picture_does_not_decode",
    "refused body",
    MESSENGER_SEND,
    CONFIG,
    message(composite(text("Here it is"), media("data:image/png;base64,@@", "image/png"))),
)
# A reference (RFC §6.4) names a media the application holds: Meta cannot
# fetch it, and an upload's media type holding a control character goes in no
# form part's header (a tab does). Each is invalid_media, before any request.
case(
    "a_composite_whose_picture_is_a_reference",
    "refused body",
    MESSENGER_SEND,
    CONFIG,
    message(composite(text("Here it is"), media("media-store://pictures/0", "image/png"))),
)
case(
    "a_data_uri_whose_media_type_holds_a_control_character",
    "refused body",
    MESSENGER_SEND,
    CONFIG,
    message(media(data_uri(PNG, "image/png\x01"), "image/png")),
)
case(
    "a_data_uri_whose_media_type_holds_a_tab",
    BODY,
    MESSENGER_SEND,
    CONFIG,
    message(media(data_uri(PNG, "image/png\t"), "image/png")),
    taken(),
)
case(
    "a_data_uri_without_a_type_for_a_media_type_holding_del",
    "refused body",
    MESSENGER_SEND,
    CONFIG,
    message(media("data:;base64," + base64.b64encode(PNG).decode("ascii"), "image/png\x7f")),
)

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
# A Graph code Meta says to wait and retry on, answered under a 400: a
# temporary failure, an application's rate limit, a user's (code 9,
# subcode 2018352). A code that is no integer is none of them.
case(
    "a_temporary_failure_under_400",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, graph_error(2, "An unexpected error has occurred. Please retry your request.")),
)
case(
    "an_application_rate_limit_under_400",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, graph_error(4, "Application request limit reached")),
)
case(
    "a_user_sending_too_fast",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, graph_error(9, "Too many messages", error_subcode=2018352)),
)
case(
    "an_error_whose_code_is_true",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, graph_error(True, "Invalid")),
)
case(
    "an_error_whose_code_is_a_float",
    REFUSAL,
    MESSENGER_SEND,
    CONFIG,
    message(),
    refused(400, graph_error(4.0, "Invalid")),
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
case("reset", FAILED, MESSENGER_SEND, CONFIG, message(), Reply(failure=RESET))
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
        "a_refusal_that_repeats_the_token": (
            "A possible defect: a refusal's message is copied into the result's metadata as "
            "the Graph API wrote it, the page access token included."
        ),
        "an_expired_token": (
            "A difference to decide: a 401 and a 429 read as the Graph API's code, where "
            "RoomKit's other providers say auth_error and rate_limit."
        ),
    },
)
