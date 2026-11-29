"""The inbound cases ``generate_voicemeup_sms_cases.py`` runs on RoomKit's
Python VoiceMeUp SMS provider.

- ``inbound``: what ``VoiceMeUpSMSProvider.parse_inbound`` (on a provider of
  its own, with no event loop running) and ``extract_voicemeup_meta`` make of
  one webhook's payload, and what the ``WebhookMeta`` read converts to.
- ``parse_inbound_steps``: a split MMS, which VoiceMeUp posts as two webhooks:
  the text with a wrapper of the message (an attachment ``*.mms.html``), then
  the media. A case runs its steps in order on one provider: a step parses a
  payload, or waits past the provider's MMS timeout, set short by
  ``configure_mms`` so the cases run in milliseconds.
- ``extract_sms_meta``: the provider's name, in any case.
"""

from __future__ import annotations

from typing import Any

from sms_capture import CHANNEL, INBOUND, READ_ANY, inbound
from voicemeup_sms_cases import CONFIG
from wire_capture import Case, annotate, registrar

CASES: list[Case] = []
case = registrar(CASES)

STEPS = "parse_inbound_steps"
# The MMS timeout of the cases that wait for it, in seconds.
TIMEOUT_SECONDS = 0.01

FILES = "https://clients.voicemeup.com/file"
MESSAGE = {
    "sms_log_id": "5237400",
    "sms_hash": "sms-hash-123",
    "datetime": "2026-01-28 14:00:02",
    "date": "2026-01-28",
    "time": "14:00:00",
    "direction": "inbound",
    "source_number": "14188050723",
    "destination_number": "14184805945",
    "client_did_id": "87289",
    "message": "Hello there",
    "status": "enabled",
    "datetime_transmission": "2026-01-28 14:00:00",
}
PICTURE = {
    **MESSAGE,
    "sms_hash": "ce650cb8-1c2d-a751-d397-31b901ec4efd",
    "message": "",
    "attachment": f"{FILES}/ce650cb8.mms.jpg",
    "attachment_size": "93002",
    "attachment_mime_type": "image/jpeg",
}


def received(base: dict[str, Any] = MESSAGE, **fields: Any) -> dict[str, Any]:
    """``base``, ``fields`` replaced, a field given ``None`` left out."""
    payload = {**base, **fields}
    return {name: value for name, value in payload.items() if value is not None}


def wrapper(text: str = "Look at this photo!", **fields: Any) -> dict[str, Any]:
    """The first webhook of a split MMS: its text, and the wrapper."""
    wrapped = {
        "sms_hash": "c3efc8a3-f901-52ac-9868-93f6e89d10f6",
        "message": text,
        "attachment": f"{FILES}/c3efc8a3.mms.html",
        "attachment_size": "343",
        "attachment_mime_type": "text/html",
    }
    return received(MESSAGE, **{**wrapped, **fields})


def part(**fields: Any) -> dict[str, Any]:
    """The second webhook of a split MMS: the media."""
    media = {
        "sms_hash": "249fad7f-dc67-09bb-52d6-cd752856bae0",
        "attachment": f"{FILES}/249fad7f.mms.jpg",
    }
    return received(PICTURE, **{**media, **fields})


def read(name: str, kinds: str, payload: dict[str, Any]) -> None:
    case(name, kinds, INBOUND, CONFIG, inbound(payload))


TEXT = "inbound text"
MEDIA = "inbound media"
TIME = "inbound time"
MALFORMED = "inbound malformed"

read("a_text_message", TEXT, MESSAGE)
read("an_empty_message", TEXT, received(message=""))
read("no_message", TEXT, received(message=None))
read("no_hash", TEXT, received(sms_hash=None))
read("no_sender", TEXT, received(source_number=None))
read("a_sender_in_e164", TEXT, received(source_number="+14188050723"))
read("no_direction", TEXT, received(direction=None))
read("an_outbound_message", TEXT, received(direction="outbound"))
read("an_empty_payload", TEXT, {})

read("a_picture", MEDIA, PICTURE)
read("a_picture_and_its_text", MEDIA, received(PICTURE, message="Look at this"))
read(
    "the_legacy_attachment_fields",
    MEDIA,
    received(
        PICTURE,
        attachment=None,
        attachment_mime_type=None,
        attachment_url=f"{FILES}/legacy.jpg",
        attachment_type="image/png",
    ),
)
read(
    "both_attachment_fields",
    MEDIA,
    received(PICTURE, attachment_url=f"{FILES}/legacy.jpg", attachment_type="image/png"),
)
read("a_picture_without_its_type", MEDIA, received(PICTURE, attachment_mime_type=None))
read("an_empty_attachment", MEDIA, received(PICTURE, attachment=""))
read("a_wrapper", MEDIA, wrapper())
read(
    "a_wrapper_in_capitals",
    MEDIA,
    received(wrapper(), attachment=f"{FILES}/C3EFC8A3.MMS.HTML"),
)

read("a_time_in_iso_8601", TIME, received(datetime_transmission="2026-01-28T14:00:00Z"))
read("a_time_with_an_offset", TIME, received(datetime_transmission="2026-01-28T14:00:00-05:00"))
read("a_time_that_is_no_time", TIME, received(datetime_transmission="yesterday"))
read("a_time_that_is_a_number", TIME, received(datetime_transmission=1769608800))
read("no_time", TIME, received(datetime_transmission=None))

read("a_message_that_is_null", MALFORMED, {**MESSAGE, "message": None})
read("a_sender_that_is_a_number", MALFORMED, received(source_number=14188050723))
read("a_hash_that_is_a_number", MALFORMED, received(sms_hash=42))

# -- A split MMS -------------------------------------------------------------------------

MMS = "inbound mms"
WAIT = {"wait": "past the timeout"}


def parse(payload: dict[str, Any], channel_id: str = CHANNEL, **more: Any) -> dict[str, Any]:
    return {"parse": payload, "channel_id": channel_id, **more}


def steps(
    name: str, on_timeout: str | None, *taken: dict[str, Any], configured: bool = True
) -> None:
    """A case of ``taken`` steps; ``on_timeout`` is the callback given
    ``configure_mms``: ``async``, ``sync`` or none, the timeout
    ``TIMEOUT_SECONDS``. Not ``configured``, the provider keeps its
    defaults."""
    configure = {"timeout_seconds": TIMEOUT_SECONDS, "on_timeout": on_timeout}
    request = {"configure_mms": configure if configured else None, "steps": list(taken)}
    case(name, MMS, STEPS, CONFIG, request)


steps("a_split_mms", "async", parse(wrapper()), parse(part()), WAIT)
steps("a_split_mms_in_the_reverse_order", "async", parse(part()), parse(wrapper()), WAIT)
steps("a_wrapper_alone", "async", parse(wrapper()), WAIT)
steps("a_wrapper_alone_and_a_callback_that_is_no_coroutine", "sync", parse(wrapper()), WAIT)
steps("a_wrapper_alone_and_no_callback", None, parse(wrapper()), WAIT)
steps("a_part_after_the_timeout", "async", parse(wrapper()), WAIT, parse(part()))
steps(
    "parts_of_two_senders",
    "async",
    parse(wrapper(source_number="14181111111")),
    parse(part(source_number="14182222222")),
    WAIT,
)
steps(
    "parts_of_two_transmission_times",
    "async",
    parse(wrapper(datetime_transmission="2026-01-28 13:00:14")),
    parse(part(datetime_transmission="2026-01-28 13:05:00")),
    WAIT,
)
steps(
    "parts_without_a_transmission_time",
    "async",
    parse(wrapper(datetime_transmission=None)),
    parse(part(datetime_transmission=None)),
    WAIT,
)
steps(
    "two_wrappers_then_their_part",
    "async",
    parse(wrapper("First text")),
    parse(wrapper("Second text")),
    parse(part()),
    WAIT,
)
steps(
    "two_wrappers_and_no_part",
    "async",
    parse(wrapper("First text")),
    parse(wrapper("Second text")),
    WAIT,
)
steps("a_part_with_its_own_text", "async", parse(wrapper()), parse(part(message="My own")), WAIT)
steps(
    "a_wrapper_without_a_hash",
    "async",
    parse(wrapper(sms_hash=None)),
    parse(part()),
    WAIT,
)
steps(
    "a_wrapper_named_by_its_type",
    "async",
    parse(wrapper(attachment=f"{FILES}/c3efc8a3.mms.htm")),
    parse(part()),
    WAIT,
)
steps(
    "a_wrapper_of_the_legacy_fields",
    "async",
    parse(
        wrapper(
            attachment=None,
            attachment_mime_type=None,
            attachment_url=f"{FILES}/c3efc8a3.mms.html",
            attachment_type="text/html",
        )
    ),
    parse(part()),
    WAIT,
)
steps(
    "parts_on_two_channels",
    "async",
    parse(wrapper(), "sms-a"),
    parse(part(), "sms-b"),
    WAIT,
)
steps(
    "a_wrapper_parsed_with_no_event_loop",
    "async",
    parse(wrapper(), running_loop=False),
    WAIT,
    parse(part()),
)
steps(
    "the_default_timeout",
    None,
    parse(wrapper()),
    parse(part()),
    configured=False,
)

NAMES = "inbound names"
for name, provider in [
    ("the_provider_s_name", "voicemeup"),
    ("the_provider_s_name_capitalized", "VoiceMeUp"),
    ("the_provider_s_name_in_capitals", "VOICEMEUP"),
]:
    case(name, NAMES, READ_ANY, {}, inbound(MESSAGE, provider=provider))

annotate(
    CASES,
    "questioned",
    {
        "a_split_mms_in_the_reverse_order": (
            "A difference to decide: a media part that comes before its wrapper is given "
            "alone, and the wrapper's text is given apart when the timeout runs out: two "
            "messages."
        ),
        "a_wrapper_alone_and_no_callback": (
            "A possible defect: with no on_timeout, the text of a wrapper whose part never "
            "comes is dropped (a warning is logged)."
        ),
        "two_wrappers_then_their_part": (
            "A possible defect: a second wrapper of the same sender, recipient and time "
            "replaces the first, whose text is lost."
        ),
        "a_part_with_its_own_text": (
            "A possible defect: the text of the media part is replaced by its wrapper's, and lost."
        ),
        "a_wrapper_parsed_with_no_event_loop": (
            "A possible defect: a wrapper parsed with no event loop running is never timed "
            "out: its text is given only if its part comes."
        ),
        "an_outbound_message": (
            "A difference to decide: a payload of direction outbound is read as an inbound "
            "message; the meta has no direction, so is_inbound is true."
        ),
        "a_wrapper": (
            "A difference to decide: extract_voicemeup_meta, and extract_sms_meta, take the "
            "wrapper of a split MMS for a media of text/html: only parse_inbound joins the "
            "two webhooks."
        ),
        "a_wrapper_in_capitals": (
            "A difference to decide: a wrapper is told by its URL's case: one in capitals is "
            "given as a media message of text/html."
        ),
    },
)
