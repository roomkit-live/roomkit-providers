"""The inbound cases ``generate_webhook_cases.py`` runs on RoomKit's Python
``parse_http_webhook``: what it makes of the JSON a caller posts to the
application (``sender_id``, ``body``, ``external_id`` and ``metadata``), the
one message it gives, and what it refuses.
"""

from __future__ import annotations

from typing import Any

from sms_capture import INBOUND, inbound
from wire_capture import Case, registrar

CASES: list[Case] = []
case = registrar(CASES)

CHANNEL = "http-main"


def read(name: str, kinds: str, payload: dict[str, Any]) -> None:
    case(name, kinds, INBOUND, {}, inbound(payload, CHANNEL))


TEXT = "inbound text"
MALFORMED = "inbound malformed"

read(
    "a_whole_message",
    TEXT,
    {"sender_id": "user-123", "body": "Hello!", "external_id": "msg-456", "metadata": {"a": 1}},
)
read("a_sender_and_a_body", TEXT, {"sender_id": "user-123", "body": "Hello!"})
read("a_sender_alone", TEXT, {"sender_id": "user-123"})
read("an_empty_body", TEXT, {"sender_id": "user-123", "body": ""})
read("text_beyond_ascii", TEXT, {"sender_id": "user-123", "body": "Bonjour ✓ 📦"})
read(
    "fields_the_parser_does_not_model",
    TEXT,
    {"sender_id": "user-123", "body": "Hi", "channel": "crm", "extra": {"deep": [1, None]}},
)
read("a_null_external_id", TEXT, {"sender_id": "user-123", "body": "Hi", "external_id": None})
read("an_empty_external_id", TEXT, {"sender_id": "user-123", "body": "Hi", "external_id": ""})
read("an_empty_sender", TEXT, {"sender_id": "", "body": "Hi"})

read("no_sender", MALFORMED, {"body": "Hi"})
read("a_null_sender", MALFORMED, {"sender_id": None, "body": "Hi"})
read("a_sender_that_is_a_number", MALFORMED, {"sender_id": 123, "body": "Hi"})
read("a_body_that_is_null", MALFORMED, {"sender_id": "user-123", "body": None})
read("a_body_that_is_a_number", MALFORMED, {"sender_id": "user-123", "body": 5})
read(
    "an_external_id_that_is_a_number",
    MALFORMED,
    {"sender_id": "user-123", "body": "Hi", "external_id": 456},
)
read("metadata_that_is_null", MALFORMED, {"sender_id": "user-123", "body": "Hi", "metadata": None})
read(
    "metadata_that_is_a_list",
    MALFORMED,
    {"sender_id": "user-123", "body": "Hi", "metadata": [1, 2]},
)
read("an_empty_payload", MALFORMED, {})
