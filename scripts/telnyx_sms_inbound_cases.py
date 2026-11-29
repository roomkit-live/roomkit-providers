"""The inbound cases ``generate_telnyx_sms_cases.py`` runs on RoomKit's Python
Telnyx SMS provider: what ``parse_telnyx_webhook`` (strict, and not) and
``extract_telnyx_meta`` make of the JSON body of a webhook, an inbound
message's or a delivery status's, and what the ``WebhookMeta`` read converts
to; and what ``extract_sms_meta`` does with the provider's name, in any case.
"""

from __future__ import annotations

import copy
from typing import Any

from sms_capture import INBOUND, READ_ANY, inbound
from wire_capture import Case, annotate, registrar

CASES: list[Case] = []
case = registrar(CASES)

PICTURE = "https://media.telnyx.example/mms/84cca175.jpg"
# A field ``received`` writes as null, where ``None`` leaves it out.
NULL = object()
RECEIVED = {
    "data": {
        "event_type": "message.received",
        "id": "b301ed3f-1490-491f-995f-6e64e69674d4",
        "occurred_at": "2026-01-28T12:00:00.000+00:00",
        "payload": {
            "direction": "inbound",
            "from": {"carrier": "Telnyx", "line_type": "Wireless", "phone_number": "+15145559999"},
            "id": "84cca175-9755-4859-b67f-4730d7f58aa3",
            "media": [],
            "messaging_profile_id": "40017a2e-1111-2222-3333-444455556666",
            "received_at": "2026-01-28T12:00:00.000+00:00",
            "record_type": "message",
            "text": "Hello there",
            "to": [{"phone_number": "+15145551234", "status": "webhook_delivered"}],
            "type": "SMS",
        },
        "record_type": "event",
    },
    "meta": {"attempt": 1, "delivered_to": "https://hooks.example.com/sms"},
}


def received(event: dict[str, Any] | None = None, **fields: Any) -> dict[str, Any]:
    """An inbound message's webhook: ``event`` replaces fields of ``data``,
    ``fields`` fields of its payload, a field given ``None`` left out, one
    given ``NULL`` written as null."""
    payload = copy.deepcopy(RECEIVED)
    for target, replaced in [(payload["data"], event or {}), (payload["data"]["payload"], fields)]:
        for name, value in replaced.items():
            if value is None:
                target.pop(name, None)
            else:
                target[name] = None if value is NULL else value
    return payload


def status(event: str, to_status: str, errors: list[Any] | None = None) -> dict[str, Any]:
    """The webhook of a message sent, of ``event``, the recipient's status
    ``to_status``."""
    return received(
        {"event_type": event},
        direction="outbound",
        **{"from": {"phone_number": "+15145551234"}},
        to=[{"phone_number": "+15145559999", "status": to_status}],
        text="Your order has shipped.",
        received_at=None,
        sent_at="2026-01-28T12:00:01.000+00:00",
        errors=errors if errors is not None else [],
    )


def read(name: str, kinds: str, payload: dict[str, Any]) -> None:
    case(name, kinds, INBOUND, {}, inbound(payload))


def picture(url: str = PICTURE, content_type: str | None = "image/jpeg") -> dict[str, Any]:
    found: dict[str, Any] = {"url": url, "size": 93002, "hash_sha256": "00" * 32}
    if content_type is not None:
        found["content_type"] = content_type
    return found


TEXT = "inbound text"
MEDIA = "inbound media"
STATUS = "inbound status"
DIRECTION = "inbound direction"
TIME = "inbound time"
MALFORMED = "inbound malformed"

read("a_text_message", TEXT, RECEIVED)
read("an_empty_text", TEXT, received(text=""))
read("no_text", TEXT, received(text=None))
read("no_time", TEXT, received(received_at=None))
read("a_sender_without_a_carrier", TEXT, received(**{"from": {"phone_number": "+15145559999"}}))
read(
    "two_recipients",
    TEXT,
    received(to=[{"phone_number": "+15145551234"}, {"phone_number": "+15145550000"}]),
)

read("a_picture", MEDIA, received(text="", media=[picture()]))
read("a_picture_and_its_text", MEDIA, received(media=[picture()]))
read(
    "two_pictures_and_a_text",
    MEDIA,
    received(media=[picture(), picture(PICTURE.replace(".jpg", ".png"), "image/png")]),
)
read("a_picture_without_its_type", MEDIA, received(text="", media=[picture(content_type=None)]))
read("a_media_without_a_url", MEDIA, received(media=[{"content_type": "image/jpeg"}]))
read("no_media_list", MEDIA, received(media=None))

read("a_message_sent", STATUS, status("message.sent", "sent"))
read("a_message_delivered", STATUS, status("message.finalized", "delivered"))
read(
    "a_message_that_failed",
    STATUS,
    status(
        "message.finalized",
        "delivery_failed",
        [{"code": "40300", "title": "Blocked as spam", "detail": "Message blocked as spam."}],
    ),
)
read(
    "a_failure_without_a_code",
    STATUS,
    status("message.finalized", "delivery_failed", [{"title": "Failed"}]),
)
read("a_message_delivered_event", STATUS, status("message.delivered", "delivered"))
read("a_message_failed_event", STATUS, status("message.failed", "failed"))
read("an_outbound_event_of_another_type", STATUS, status("message.queued", "queued"))

read("a_received_event_going_outbound", DIRECTION, received(direction="outbound"))
read("a_sent_event_coming_inbound", DIRECTION, received({"event_type": "message.sent"}))
read("a_received_event_without_a_direction", DIRECTION, received(direction=None))
read("an_inbound_message_without_an_event_type", DIRECTION, received({"event_type": None}))
read("an_event_type_in_capitals", DIRECTION, received({"event_type": "MESSAGE.RECEIVED"}))
read("a_direction_in_capitals", DIRECTION, received(direction="INBOUND"))

read("a_time_without_a_zone", TIME, received(received_at="2026-01-28T12:00:00"))
read("a_time_in_z", TIME, received(received_at="2026-01-28T12:00:00Z"))
read("a_time_that_is_no_time", TIME, received(received_at="yesterday"))

read("no_data", MALFORMED, {"meta": {"attempt": 1}})
read("data_without_a_payload", MALFORMED, {"data": {"event_type": "message.received"}})
read("data_that_is_null", MALFORMED, {"data": None})
read("no_sender", MALFORMED, received(**{"from": None}))
read("a_sender_without_a_number", MALFORMED, received(**{"from": {"carrier": "Telnyx"}}))
read("no_recipient", MALFORMED, received(to=None))
read("an_empty_recipient_list", MALFORMED, received(to=[]))
read("no_message_id", MALFORMED, received(id=None))
read("a_text_that_is_null", MALFORMED, received(text=NULL))
read(
    "an_outbound_event_type_that_is_a_list",
    MALFORMED,
    received({"event_type": ["message.sent"]}, direction="outbound"),
)
read(
    "a_failure_whose_error_is_no_object",
    MALFORMED,
    status("message.finalized", "delivery_failed", ["Blocked"]),
)

NAMES = "inbound names"
for name, provider in [
    ("the_provider_s_name", "telnyx"),
    ("the_provider_s_name_capitalized", "Telnyx"),
    ("the_provider_s_name_in_capitals", "TELNYX"),
]:
    case(name, NAMES, READ_ANY, {}, inbound(RECEIVED, provider=provider))

annotate(
    CASES,
    "questioned",
    {
        "a_sent_event_coming_inbound": (
            "A difference to decide: the strict parser refuses it, while the meta reads it as "
            "inbound: a direction is read before an event type."
        ),
        "a_message_delivered": (
            "A difference to decide: to_status's status is the event's name without "
            "'message.' (finalized), not the recipient's status (delivered, delivery_failed)."
        ),
        "no_data": (
            "A difference to decide: a payload with nothing in it reads as an inbound message "
            "of no text from no sender: is_inbound is true by default."
        ),
        "a_message_delivered_event": (
            "A difference to decide: is_status takes message.delivered and message.failed, "
            "which Telnyx does not send; its message.finalized carries the outcome."
        ),
        "an_outbound_event_of_another_type": (
            "A difference to decide: an outbound webhook of another event is neither inbound "
            "nor a status, yet to_status converts it."
        ),
        "no_sender": (
            "A possible defect: a payload the strict check takes for inbound raises KeyError "
            "or IndexError out of the parser where a field it reads is missing."
        ),
    },
)
