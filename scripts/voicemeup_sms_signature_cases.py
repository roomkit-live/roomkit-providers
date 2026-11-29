"""The signature cases ``generate_voicemeup_sms_cases.py`` runs on RoomKit's
Python VoiceMeUp SMS provider. It checks no signature: ``verify_signature`` is
``SMSProvider``'s, which raises ``NotImplementedError`` whatever it is given.
"""

from __future__ import annotations

from sms_capture import VERIFY, signed
from voicemeup_sms_cases import CONFIG
from wire_capture import Case, registrar

CASES: list[Case] = []
case = registrar(CASES)

BODY = '{"sms_hash": "sms-hash-123", "message": "Hello there"}'

case("a_signature", "signature error", VERIFY, CONFIG, signed(BODY, "c2lnbmF0dXJl"))
case(
    "a_signature_and_a_timestamp",
    "signature error",
    VERIFY,
    CONFIG,
    signed(BODY, "c2lnbmF0dXJl", "1767225600"),
)
