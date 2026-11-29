"""The signature cases ``generate_telnyx_sms_cases.py`` runs on RoomKit's Python
Telnyx SMS provider: what its ``verify_signature`` decides of a webhook's body
and its ``Telnyx-Signature-Ed25519`` and ``Telnyx-Timestamp`` headers, the
clock stopped at ``wire_capture.NOW``.

Telnyx signs ``<timestamp>|<body>`` with its Ed25519 key; the signature is in
base64, as is the public key the provider is built with. RoomKit's Python also
refuses a timestamp more than ``tolerance_seconds`` (300 by default) from its
clock. The keys here are made by this file from fixed seeds (``KEY_SEED``,
``OTHER_SEED``): no key is a real one, and the signatures are the same at
every run.
"""

from __future__ import annotations

import base64
import hashlib
import json

from nacl.signing import SigningKey
from sms_capture import VERIFY, signed
from telnyx_sms_cases import CONFIG
from wire_capture import NOW, Case, annotate, registrar

CASES: list[Case] = []
case = registrar(CASES)

KEY_SEED = hashlib.sha256(b"roomkit-providers: the Telnyx key of the cases").digest()
OTHER_SEED = hashlib.sha256(b"roomkit-providers: another Telnyx key").digest()
SIGNER = SigningKey(KEY_SEED)
OTHER = SigningKey(OTHER_SEED)
PUBLIC_KEY = base64.b64encode(bytes(SIGNER.verify_key)).decode("ascii")

STAMP = str(int(NOW))
BODY = json.dumps(
    {
        "data": {
            "event_type": "message.received",
            "id": "b301ed3f-1490-491f-995f-6e64e69674d4",
            "occurred_at": "2026-01-01T00:00:00.000+00:00",
            "payload": {
                "direction": "inbound",
                "from": {"phone_number": "+15145559999"},
                "id": "84cca175-9755-4859-b67f-4730d7f58aa3",
                "text": "Hello there",
                "to": [{"phone_number": "+15145551234"}],
                "type": "SMS",
            },
            "record_type": "event",
        },
        "meta": {"attempt": 1, "delivered_to": "https://hooks.example.com/sms"},
    }
)


def signature(timestamp: str, body: str | bytes = BODY, key: SigningKey = SIGNER) -> str:
    data = body.encode("utf-8") if isinstance(body, str) else body
    return base64.b64encode(key.sign(f"{timestamp}|".encode() + data).signature).decode()


def check(
    name: str,
    kinds: str,
    sig: str | None,
    timestamp: str | None = STAMP,
    body: str | bytes = BODY,
    public_key: str | None = PUBLIC_KEY,
    **more: object,
) -> None:
    config = {**CONFIG, "public_key": public_key}
    case(name, kinds, VERIFY, config, signed(body, sig, timestamp, **more))


def at(offset: int) -> str:
    return str(int(NOW) + offset)


VALID = signature(STAMP)
VALID_KIND = "signature valid"
INVALID = "signature invalid"
WINDOW = "signature window"
MALFORMED = "signature malformed"
ERROR = "signature error"

check("a_valid_signature", VALID_KIND, VALID)
check("an_empty_body", VALID_KIND, signature(STAMP, ""), body="")
check("a_body_that_is_no_utf8", VALID_KIND, signature(STAMP, b"\xff\xfe"), body=b"\xff\xfe")

check("a_signature_of_another_key", INVALID, signature(STAMP, key=OTHER))
check("a_tampered_body", INVALID, VALID, body=BODY.replace("Hello there", "Send money"))
check("another_timestamp_than_the_signed_one", INVALID, VALID, timestamp=at(1))
check(
    "a_signature_of_the_body_alone",
    INVALID,
    base64.b64encode(SIGNER.sign(BODY.encode()).signature).decode(),
)
check("an_empty_signature", INVALID, "")
check("no_signature", INVALID, None)

for offset, kinds in [(-300, VALID_KIND), (-301, WINDOW), (300, VALID_KIND), (301, WINDOW)]:
    side = "past" if offset < 0 else "future"
    name = f"a_timestamp_{abs(offset)}_seconds_in_the_{side}"
    check(name, kinds, signature(at(offset)), timestamp=at(offset))
check("an_hour_old_timestamp", WINDOW, signature(at(-3600)), timestamp=at(-3600))
check(
    "an_hour_old_timestamp_and_a_wider_window",
    VALID_KIND,
    signature(at(-3600)),
    timestamp=at(-3600),
    tolerance_seconds=7200,
)
check("a_window_of_none", VALID_KIND, VALID, tolerance_seconds=0)
check(
    "a_window_of_none_and_a_second_old_timestamp",
    WINDOW,
    signature(at(-1)),
    timestamp=at(-1),
    tolerance_seconds=0,
)
check("a_timestamp_in_milliseconds", WINDOW, signature(STAMP + "000"), timestamp=STAMP + "000")

for name, stamp in [
    ("a_timestamp_and_spaces", f" {STAMP} "),
    ("a_timestamp_and_a_plus_sign", f"+{STAMP}"),
    ("a_timestamp_and_underscores", f"{STAMP[:4]}_{STAMP[4:]}"),
    (
        "a_timestamp_of_arabic_indic_digits",
        STAMP.translate(str.maketrans("0123456789", "٠١٢٣٤٥٦٧٨٩")),
    ),
    ("a_timestamp_and_leading_zeros", f"00{STAMP}"),
]:
    check(name, VALID_KIND, signature(stamp), timestamp=stamp)
for name, stamp in [
    ("a_timestamp_with_a_fraction", f"{STAMP}.0"),
    ("a_timestamp_that_is_no_number", "now"),
    ("a_timestamp_in_iso_8601", "2026-01-01T00:00:00Z"),
]:
    check(name, MALFORMED, signature(stamp), timestamp=stamp)
check("an_empty_timestamp", MALFORMED, VALID, timestamp="")
check("no_timestamp", MALFORMED, VALID, timestamp=None)

check("a_signature_without_its_padding", MALFORMED, VALID.rstrip("="))
check("a_signature_and_characters_outside_base64", MALFORMED, VALID[:10] + "!\n *" + VALID[10:])
URL_SAFE = VALID.replace("+", "-").replace("/", "_")
if URL_SAFE == VALID:
    raise AssertionError("the signature has no character URL-safe base64 writes otherwise")
check("a_signature_in_url_safe_base64", MALFORMED, URL_SAFE)
check("a_signature_in_hexadecimal", MALFORMED, base64.b64decode(VALID).hex())
check("a_truncated_signature", MALFORMED, base64.b64encode(base64.b64decode(VALID)[:63]).decode())
check("a_signature_that_is_no_base64", MALFORMED, "not a signature")

check(
    "a_public_key_of_another_key",
    INVALID,
    VALID,
    public_key=base64.b64encode(bytes(OTHER.verify_key)).decode(),
)
check("a_public_key_that_is_no_base64", MALFORMED, VALID, public_key="not a key!")
check("a_public_key_in_hexadecimal", MALFORMED, VALID, public_key=bytes(SIGNER.verify_key).hex())
check("a_truncated_public_key", MALFORMED, VALID, public_key=PUBLIC_KEY[:-8])
check("no_public_key", ERROR, VALID, public_key=None)
check("an_empty_public_key", ERROR, VALID, public_key="")

annotate(
    CASES,
    "questioned",
    {
        "a_timestamp_and_underscores": (
            "A difference to decide: the timestamp is read by Python's int(), which takes "
            "spaces around it, a sign, underscores between digits and any Unicode digit."
        ),
        "a_signature_and_characters_outside_base64": (
            "A difference to decide: the signature is decoded by base64.b64decode, which "
            "drops every character outside the base64 alphabet before it decodes."
        ),
    },
)
