"""The inbound cases ``generate_sinch_sms_cases.py`` runs on RoomKit's Python
Sinch SMS provider: what ``parse_sinch_webhook`` and ``extract_sinch_meta``
make of the JSON body of an inbound webhook, and what the ``WebhookMeta`` read
converts to; and what ``extract_sms_meta`` does with the provider's name, in
any case.
"""

from __future__ import annotations

from typing import Any

from sms_capture import INBOUND, READ_ANY, inbound
from wire_capture import Case, annotate, registrar

CASES: list[Case] = []
case = registrar(CASES)

MESSAGE = {
    "id": "01FC66621XXXXX119Z8PMV1QPQ",
    "type": "mo_text",
    "from": "15145559999",
    "to": "15145551234",
    "body": "Hello there",
    "received_at": "2026-01-28T12:00:00.000Z",
    "operator_id": "302720",
    "client_reference": "ref-1",
}
PICTURE = "https://media.sinch.com/mms/01FC.jpg"


def received(**fields: Any) -> dict[str, Any]:
    """An inbound message's webhook, ``fields`` replaced, a field given
    ``None`` left out; ``from_`` stands for ``from``."""
    if "from_" in fields:
        fields["from"] = fields.pop("from_")
    payload = {**MESSAGE, **fields}
    return {name: value for name, value in payload.items() if value is not None}


def read(name: str, kinds: str, payload: dict[str, Any]) -> None:
    case(name, kinds, INBOUND, {}, inbound(payload))


TEXT = "inbound text"
SENDER = "inbound sender"
MEDIA = "inbound media"
TIME = "inbound time"
MALFORMED = "inbound malformed"

read("a_text_message", TEXT, MESSAGE)
read("an_empty_body", TEXT, received(body=""))
read("no_body", TEXT, received(body=None))
read("no_id", TEXT, received(id=None))
read("no_recipient", TEXT, received(to=None))
read("no_operator_or_reference", TEXT, received(operator_id=None, client_reference=None))
read("an_empty_payload", TEXT, {})
read(
    "a_delivery_report",
    TEXT,
    {
        "type": "delivery_report_sms",
        "batch_id": "01FC66621XXXXX119Z8PMV1QPQ",
        "statuses": [{"code": 0, "status": "Delivered", "count": 1}],
        "total_message_count": 1,
    },
)

read("a_sender_in_e164", SENDER, received(from_="+15145559999"))
read("a_short_code_sender", SENDER, received(from_="12345"))
read("an_alphanumeric_sender", SENDER, received(from_="ACME"))
read("a_sender_of_digits_and_spaces", SENDER, received(from_="1 514 555 9999"))
read("a_sender_of_arabic_indic_digits", SENDER, received(from_="١٥١٤٥٥٥٩٩٩٩"))
read("a_sender_of_superscript_digits", SENDER, received(from_="²³"))
read("an_empty_sender", SENDER, received(from_=""))
read("no_sender", SENDER, received(from_=None))

read("a_picture", MEDIA, received(body="", media=[{"url": PICTURE, "mimeType": "image/jpeg"}]))
read(
    "a_picture_and_its_text",
    MEDIA,
    received(media=[{"url": PICTURE, "mimeType": "image/jpeg"}]),
)
read(
    "two_pictures",
    MEDIA,
    received(
        media=[
            {"url": PICTURE, "mimeType": "image/jpeg"},
            {"url": PICTURE.replace(".jpg", ".png"), "mimeType": "image/png"},
        ]
    ),
)
read("a_picture_without_its_type", MEDIA, received(body="", media=[{"url": PICTURE}]))
read("a_media_without_a_url", MEDIA, received(media=[{"mimeType": "image/jpeg"}]))
read("an_empty_media_list", MEDIA, received(media=[]))

read("a_time_without_a_zone", TIME, received(received_at="2026-01-28T12:00:00"))
read("a_time_with_an_offset", TIME, received(received_at="2026-01-28T08:00:00-04:00"))
read("a_time_that_is_no_time", TIME, received(received_at="yesterday"))
read("a_time_that_is_a_number", TIME, received(received_at=1769601600))
read("no_time", TIME, received(received_at=None))

read("a_sender_that_is_a_number", MALFORMED, received(from_=15145559999))
read("a_body_that_is_null", MALFORMED, {**MESSAGE, "body": None})
read("a_body_that_is_an_object", MALFORMED, received(body={"message": "Hi", "url": PICTURE}))
read("media_that_is_null", MALFORMED, received(media=None) | {"media": None})
read("media_that_are_no_objects", MALFORMED, received(media=[PICTURE]))
read("an_id_that_is_a_number", MALFORMED, received(id=42))

NAMES = "inbound names"
for name, provider in [
    ("the_provider_s_name", "sinch"),
    ("the_provider_s_name_capitalized", "Sinch"),
    ("the_provider_s_name_in_capitals", "SINCH"),
]:
    case(name, NAMES, READ_ANY, {}, inbound(MESSAGE, provider=provider))

annotate(
    CASES,
    "questioned",
    {
        "a_text_message": (
            "A possible defect: parse_sinch_webhook gives a sender of digits a '+', "
            "extract_sinch_meta and its to_inbound do not: one webhook, two senders."
        ),
        "a_short_code_sender": (
            "A difference to decide: every sender of digits alone is given a '+', a short "
            "code included."
        ),
        "a_sender_of_arabic_indic_digits": (
            "A difference to decide: a sender is taken as digits by str.isdigit, which "
            "accepts any Unicode digit, and given a '+'."
        ),
        "a_sender_that_is_a_number": (
            "A possible defect: a sender that is a JSON number raises AttributeError out of "
            "the parser."
        ),
        "a_delivery_report": (
            "A difference to decide: a delivery report is read as an inbound message of no "
            "text from no sender."
        ),
    },
)
