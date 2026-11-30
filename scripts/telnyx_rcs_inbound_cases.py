"""The inbound cases ``generate_telnyx_rcs_cases.py`` runs on RoomKit's Python
``parse_telnyx_rcs_webhook``, strict and not: what it makes of the JSON a
webhook posts (``data.event_type``, ``data.payload``: the sender's number,
the agent, the text, the media, a file the user sent, a suggestion's
response, a location), and what it refuses as no message received.
"""

from __future__ import annotations

from typing import Any

from rcs_capture import CHANNEL
from sms_capture import INBOUND, inbound
from wire_capture import Case, annotate, registrar

CASES: list[Case] = []
case = registrar(CASES)

AGENT = {"agent_id": "roomkit_test_agent", "agent_name": "RoomKit Test"}
PICTURE = "https://media.telnyx.example/rcs/picture.jpg"
FILE = "https://media.telnyx.example/rcs/menu.pdf"

MESSAGE: dict[str, Any] = {
    "id": "b0c7e8cb-6227-4c74-9f32-c7f80c30934b",
    "record_type": "message",
    "direction": "inbound",
    "type": "RCS",
    "from": {"phone_number": "+15145559999", "carrier": "Example Mobile"},
    "to": AGENT,
    "text": "Hello from RCS",
    "media": [],
    "received_at": "2026-01-01T00:00:00.000+00:00",
}


def webhook(event_type: Any = "message.received", **fields: Any) -> dict[str, Any]:
    """A webhook of ``event_type`` around the message, ``fields`` replaced,
    a field given ``None`` left out."""
    payload = {**MESSAGE, **fields}
    message = {name: value for name, value in payload.items() if value is not None}
    return {
        "data": {
            "event_type": event_type,
            "id": "4ee8c3a6-4995-4309-a3c6-38e3db9ea4be",
            "occurred_at": "2026-01-01T00:00:00.000+00:00",
            "payload": message,
            "record_type": "event",
        },
        "meta": {"attempt": 1, "delivered_to": "https://example.com/webhooks"},
    }


def read(name: str, kinds: str, payload: dict[str, Any]) -> None:
    case(name, kinds, INBOUND, {}, inbound(payload, CHANNEL))


TEXT = "inbound text"
MEDIA = "inbound media"
RICH = "inbound rich"
REFUSED = "inbound refused"
MALFORMED = "inbound malformed"

read("a_text_message", TEXT, webhook())
read("an_empty_text", TEXT, webhook(text=""))
read("no_text", TEXT, webhook(text=None))
read("no_sender", TEXT, webhook(**{"from": None}))
read("a_sender_without_a_number", TEXT, webhook(**{"from": {"carrier": "Example"}}))
read("no_agent", TEXT, webhook(to=None))
read("no_message_id", TEXT, webhook(id=None))
read("an_empty_message_id", TEXT, webhook(id=""))
read("no_time_received", TEXT, webhook(received_at=None))
read("no_type", TEXT, webhook(type=None))
read("a_message_carried_over_sms", TEXT, webhook(type="SMS"))

read("a_picture", MEDIA, webhook(text="", media=[{"url": PICTURE, "content_type": "image/jpeg"}]))
read(
    "a_picture_and_its_text",
    MEDIA,
    webhook(media=[{"url": PICTURE, "content_type": "image/jpeg"}]),
)
read(
    "two_pictures",
    MEDIA,
    webhook(
        media=[
            {"url": PICTURE, "content_type": "image/jpeg"},
            {"url": PICTURE + "?2", "content_type": "image/png"},
        ]
    ),
)
read("a_picture_without_its_type", MEDIA, webhook(media=[{"url": PICTURE}]))
read("a_picture_without_its_url", MEDIA, webhook(media=[{"content_type": "image/jpeg"}]))
read("a_picture_whose_url_is_empty", MEDIA, webhook(media=[{"url": ""}]))
read(
    "a_file_the_user_sent",
    MEDIA,
    webhook(
        text="",
        user_file={"payload": {"file_uri": FILE, "mime_type": "application/pdf", "file_size": 9}},
    ),
)
read(
    "a_picture_and_a_file",
    MEDIA,
    webhook(
        media=[{"url": PICTURE, "content_type": "image/jpeg"}],
        user_file={"payload": {"file_uri": FILE, "mime_type": "application/pdf"}},
    ),
)
read("a_file_without_its_uri", MEDIA, webhook(user_file={"payload": {"mime_type": "image/png"}}))
read("a_file_without_its_payload", MEDIA, webhook(user_file={"thumbnail": {}}))

read(
    "a_suggestion_s_response",
    RICH,
    webhook(text="Yes", suggestion_response={"postback_data": "confirm", "text": "Yes"}),
)
read(
    "a_location",
    RICH,
    webhook(text="", location={"latitude": 45.5, "longitude": -73.6}),
)

read("a_delivery_status", REFUSED, webhook("message.finalized", direction="outbound"))
read("a_message_sent", REFUSED, webhook("message.sent", direction="outbound"))
read("an_outbound_message_received", REFUSED, webhook(direction="outbound"))
read("no_direction", REFUSED, webhook(direction=None))
read("no_event_type", REFUSED, webhook(None))
read("an_empty_payload", REFUSED, {})
read("data_without_a_payload", REFUSED, {"data": {"event_type": "message.received"}})

read("a_picture_that_is_null", MALFORMED, webhook(media=[None]))
FILE_NULL = webhook()
FILE_NULL["data"]["payload"]["user_file"] = None
read("a_file_that_is_null", MALFORMED, FILE_NULL)
MEDIA_NULL = webhook()
MEDIA_NULL["data"]["payload"]["media"] = None
read("media_that_are_null", MALFORMED, MEDIA_NULL)
read("a_sender_that_is_text", MALFORMED, webhook(**{"from": "+15145559999"}))
read("a_text_that_is_no_text", MALFORMED, webhook(text=42))
read("a_message_id_that_is_a_number", MALFORMED, webhook(id=7))
read("data_that_is_a_list", MALFORMED, {"data": []})

annotate(
    CASES,
    "questioned",
    {
        "a_message_carried_over_sms": (
            "A difference to decide: the type Telnyx names is copied into the metadata, RCS "
            "or not; the message reads alike."
        ),
        "a_file_without_its_payload": (
            "A difference to decide: a user_file with no payload is read as no file, its "
            "other members dropped."
        ),
        "a_sender_that_is_text": (
            "A possible defect: a sender written as a text, not an object, raises "
            "AttributeError out of the parser."
        ),
    },
)
