"""The inbound cases ``generate_twilio_sms_cases.py`` runs on RoomKit's Python
Twilio SMS provider: what ``parse_twilio_webhook`` and ``extract_twilio_meta``
make of the form a webhook posts, decoded into a dict, and what the
``WebhookMeta`` read converts to; and what ``extract_sms_meta`` does with the
provider's name, in any case, and with a name it does not know.
"""

from __future__ import annotations

from typing import Any

from sms_capture import INBOUND, READ_ANY, inbound
from twilio_sms_signature_cases import FORM
from wire_capture import Case, annotate, registrar

CASES: list[Case] = []
case = registrar(CASES)

MESSAGE = dict(FORM)
PICTURE = "https://api.twilio.com/2010-04-01/Accounts/AC01/Messages/MM01/Media/ME0"


def received(**fields: Any) -> dict[str, Any]:
    """The webhook of an inbound message, ``fields`` replaced, a field given
    ``None`` left out."""
    payload = {**MESSAGE, **fields}
    return {name: value for name, value in payload.items() if value is not None}


def with_media(count: int, body: str = "", **fields: Any) -> dict[str, Any]:
    media: dict[str, Any] = {"NumMedia": str(count)}
    for at in range(count):
        media[f"MediaUrl{at}"] = f"{PICTURE}{at}"
        media[f"MediaContentType{at}"] = "image/jpeg"
    return received(**{"Body": body, **media, **fields})


def read(name: str, kinds: str, payload: dict[str, Any]) -> None:
    case(name, kinds, INBOUND, {}, inbound(payload))


TEXT = "inbound text"
MEDIA = "inbound media"
MALFORMED = "inbound malformed"

read("a_text_message", TEXT, MESSAGE)
read("an_empty_body", TEXT, received(Body=""))
read("no_body", TEXT, received(Body=None))
read("no_sender", TEXT, received(From=None))
read("no_recipient", TEXT, received(To=None))
read("no_message_sid", TEXT, received(MessageSid=None))
read("an_empty_message_sid", TEXT, received(MessageSid=""))
read("a_whatsapp_sender", TEXT, received(From="whatsapp:+15145559999"))
read("no_city_state_or_country", TEXT, received(FromCity=None, FromState=None, FromCountry=None))
read("only_a_sender", TEXT, {"From": "+15145559999"})
read("an_empty_payload", TEXT, {})
read(
    "a_status_callback",
    TEXT,
    {
        "MessageSid": "SM0001",
        "MessageStatus": "delivered",
        "SmsStatus": "delivered",
        "To": "+15145559999",
        "From": "+15145551234",
        "AccountSid": MESSAGE["AccountSid"],
        "ApiVersion": "2010-04-01",
    },
)

read("a_picture", MEDIA, with_media(1))
read("a_picture_and_its_text", MEDIA, with_media(1, "Look at this"))
read("two_pictures_and_a_text", MEDIA, with_media(2, "Two of them"))
read(
    "a_picture_without_its_type",
    MEDIA,
    received(NumMedia="1", MediaUrl0=f"{PICTURE}0"),
)
read(
    "a_count_beyond_its_urls",
    MEDIA,
    received(NumMedia="3", MediaUrl1=f"{PICTURE}1", MediaContentType1="image/png"),
)
read("an_empty_media_url", MEDIA, received(NumMedia="1", MediaUrl0="", MediaContentType0="x"))
read("twenty_one_pictures", MEDIA, with_media(21))
read("urls_and_no_count", MEDIA, received(NumMedia=None, MediaUrl0=f"{PICTURE}0"))
read("a_count_of_spaces_and_digits", MEDIA, with_media(1, NumMedia=" 1 "))
read("a_count_that_is_a_number", MEDIA, with_media(1, NumMedia=1))
read("a_negative_count", MEDIA, with_media(1, NumMedia="-1"))

read("a_count_that_is_no_number", MALFORMED, with_media(1, NumMedia="one"))
read("a_count_that_is_a_decimal", MALFORMED, with_media(1, NumMedia="1.0"))
read("a_body_that_is_null", MALFORMED, received(Body=None) | {"Body": None})
read("a_sender_that_is_null", MALFORMED, received(From=None) | {"From": None})
read("a_message_sid_that_is_a_number", MALFORMED, received(MessageSid=42))

# -- extract_sms_meta --------------------------------------------------------------------

NAMES = "inbound names"
for name, provider in [
    ("the_provider_s_name", "twilio"),
    ("the_provider_s_name_capitalized", "Twilio"),
    ("the_provider_s_name_in_capitals", "TWILIO"),
    ("the_provider_s_name_and_a_space", "twilio "),
    ("an_unknown_provider", "plivo"),
    ("an_empty_provider_name", ""),
]:
    case(name, NAMES, READ_ANY, {}, inbound(MESSAGE, provider=provider))

annotate(
    CASES,
    "questioned",
    {
        "a_status_callback": (
            "A difference to decide: a status callback is read as an inbound message of no "
            "text: is_inbound is true and is_status false, Twilio's meta having no direction."
        ),
        "a_count_that_is_no_number": (
            "A possible defect: a NumMedia that is no integer raises ValueError out of the "
            "parser and the reader."
        ),
    },
)
