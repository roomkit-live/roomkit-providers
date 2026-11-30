"""The inbound cases ``generate_messenger_cases.py`` runs on RoomKit's
Python ``parse_messenger_webhook``: what it makes of the JSON a webhook
posts, the messages of each ``entry[].messaging[]`` that carries a
``message.text``, and what it skips or refuses.
"""

from __future__ import annotations

from typing import Any

from sms_capture import INBOUND, inbound
from wire_capture import Case, annotate, registrar

CASES: list[Case] = []
case = registrar(CASES)

CHANNEL = "messenger-main"
PAGE = "1122334455"
USER = "4815162342"


def event(text: Any = "Hello", mid: Any = "m_0001", **fields: Any) -> dict[str, Any]:
    """One messaging event of a text message, ``fields`` replaced, a field
    given ``None`` left out."""
    message = {"mid": mid, "text": text}
    message = {name: value for name, value in message.items() if value is not None}
    written: dict[str, Any] = {
        "sender": {"id": USER},
        "recipient": {"id": PAGE},
        "timestamp": 1767225600000,
        "message": message,
        **fields,
    }
    return {name: value for name, value in written.items() if value is not None}


def webhook(*entries: list[dict[str, Any]]) -> dict[str, Any]:
    """A webhook of the page, one entry per list of events."""
    return {
        "object": "page",
        "entry": [{"id": PAGE, "time": 1767225600000, "messaging": events} for events in entries],
    }


def read(name: str, kinds: str, payload: dict[str, Any]) -> None:
    case(name, kinds, INBOUND, {}, inbound(payload, CHANNEL))


TEXT = "inbound text"
SKIPPED = "inbound skipped"
MALFORMED = "inbound malformed"

read("a_text_message", TEXT, webhook([event()]))
read("two_messages_in_an_entry", TEXT, webhook([event(), event("Again", "m_0002")]))
read("two_entries", TEXT, webhook([event()], [event("Second", "m_0002")]))
read("an_empty_text", TEXT, webhook([event("")]))
read("text_beyond_ascii", TEXT, webhook([event("Bonjour ✓ 📦")]))
read("no_message_id", TEXT, webhook([event(mid=None)]))
read("an_empty_message_id", TEXT, webhook([event(mid="")]))
read("no_sender", TEXT, webhook([event(sender=None)]))
read("a_sender_without_an_id", TEXT, webhook([event(sender={})]))
read("no_recipient", TEXT, webhook([event(recipient=None)]))
read("no_timestamp", TEXT, webhook([event(timestamp=None)]))
read(
    "an_echo_of_the_page",
    TEXT,
    webhook([event(message={"mid": "m_e", "text": "Sent", "is_echo": True})]),
)
read(
    "a_quick_reply",
    TEXT,
    webhook([event(message={"mid": "m_q", "text": "Yes", "quick_reply": {"payload": "Y"}})]),
)

read("a_postback", SKIPPED, webhook([event(message=None, postback={"payload": "GO"})]))
read("a_read_receipt", SKIPPED, webhook([event(message=None, read={"watermark": 1})]))
read(
    "a_picture_without_text",
    SKIPPED,
    webhook([event(message={"mid": "m_p", "attachments": [{"type": "image"}]})]),
)
read("a_text_and_a_postback", SKIPPED, webhook([event(), event(message=None, postback={})]))
read("no_entry", SKIPPED, {"object": "page"})
read("an_entry_without_messaging", SKIPPED, {"object": "page", "entry": [{"id": PAGE}]})
read("an_empty_payload", SKIPPED, {})

read("a_text_that_is_null", MALFORMED, webhook([event(message={"mid": "m", "text": None})]))
read("a_text_that_is_a_number", MALFORMED, webhook([event(42)]))
read("a_message_id_that_is_a_number", MALFORMED, webhook([event(mid=7)]))
read("a_sender_that_is_text", MALFORMED, webhook([event(sender="4815162342")]))
read("a_sender_id_that_is_a_number", MALFORMED, webhook([event(sender={"id": 4815162342})]))
read("an_event_that_is_null", MALFORMED, {"object": "page", "entry": [{"messaging": [None]}]})
read("entries_that_are_an_object", MALFORMED, {"object": "page", "entry": {"id": PAGE}})
read("a_message_that_is_text", MALFORMED, webhook([event(message="Hello")]))

annotate(
    CASES,
    "questioned",
    {
        "an_echo_of_the_page": (
            "A difference to decide: an echo of a message the page sent is read as one the "
            "user sent."
        ),
        "a_text_and_a_postback": (
            "A difference to decide: a postback is skipped, its payload lost to the room."
        ),
        "a_sender_that_is_text": (
            "A possible defect: a sender written as a text raises AttributeError out of the parser."
        ),
    },
)
