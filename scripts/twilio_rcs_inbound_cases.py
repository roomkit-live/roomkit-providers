"""The inbound cases ``generate_twilio_rcs_cases.py`` runs on RoomKit's Python
``parse_twilio_rcs_webhook``: what it makes of the form a webhook posts,
decoded into a dict.

Its reading is the SMS parser's (``parse_twilio_payload``) with the channel
Twilio names and the messaging service in the message's metadata: every
payload of the SMS inbound cases is read again, then those that name, or
leave out, what RCS adds.
"""

from __future__ import annotations

from dataclasses import replace
from typing import Any

import twilio_sms_inbound_cases
from rcs_capture import CHANNEL
from sms_capture import INBOUND, inbound
from twilio_sms_inbound_cases import received
from wire_capture import Case, registrar

CASES: list[Case] = [
    replace(found, request={**found.request, "channel_id": CHANNEL})
    for found in twilio_sms_inbound_cases.CASES
    if found.call == INBOUND
]
case = registrar(CASES)

SERVICE = "MG0123456789abcdef0123456789abcdef"


def read(name: str, kinds: str, payload: dict[str, Any]) -> None:
    case(name, kinds, INBOUND, {}, inbound(payload, CHANNEL))


RCS = "inbound rcs"
read("an_rcs_message", RCS, received(Channel="rcs", MessagingServiceSid=SERVICE))
read("an_rcs_message_without_its_channel", RCS, received(MessagingServiceSid=SERVICE))
read("a_message_carried_over_sms", RCS, received(Channel="sms", MessagingServiceSid=SERVICE))
read("an_empty_channel", RCS, received(Channel="", MessagingServiceSid=""))
read("a_channel_that_is_no_text", RCS, received(Channel=7, MessagingServiceSid=None))
