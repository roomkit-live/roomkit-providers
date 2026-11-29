"""The signature cases ``generate_sinch_sms_cases.py`` runs on RoomKit's Python
Sinch SMS provider: what its ``verify_signature`` decides of a webhook's body
and the signature header it is given.

RoomKit's Python checks the HMAC-SHA1 of the body alone, keyed by the
configuration's ``webhook_secret``, in base64; the timestamp it is passed is
not read. The signatures here are computed by this file that way, with the
configuration's placeholder secret or another one.
"""

from __future__ import annotations

import base64
import hashlib
import hmac
import json

from sinch_sms_cases import CONFIG
from sms_capture import VERIFY, signed
from wire_capture import Case, annotate, registrar

CASES: list[Case] = []
case = registrar(CASES)

SECRET = "placeholder-webhook-secret"
SIGNING = {**CONFIG, "webhook_secret": SECRET}

BODY = json.dumps(
    {
        "id": "01FC66621XXXXX119Z8PMV1QPQ",
        "type": "mo_text",
        "from": "15145559999",
        "to": "15145551234",
        "body": "Hello there",
        "received_at": "2026-01-01T00:00:00.000Z",
    }
)


def signature(body: str | bytes, secret: str = SECRET) -> str:
    data = body.encode("utf-8") if isinstance(body, str) else body
    return base64.b64encode(hmac.new(secret.encode(), data, hashlib.sha1).digest()).decode()


def check(
    name: str,
    kinds: str,
    body: str | bytes,
    sig: str | None,
    timestamp: str | None = None,
    config: dict | None = None,
) -> None:
    case(name, kinds, VERIFY, config or SIGNING, signed(body, sig, timestamp))


VALID = signature(BODY)
VALID_KIND = "signature valid"
INVALID = "signature invalid"
MALFORMED = "signature malformed"
ERROR = "signature error"

check("a_valid_signature", VALID_KIND, BODY, VALID)
check("a_valid_signature_and_a_timestamp", VALID_KIND, BODY, VALID, "1767225600")
check("a_valid_signature_and_any_timestamp", VALID_KIND, BODY, VALID, "not a time")
check("an_empty_body", VALID_KIND, "", signature(""))
check("a_body_that_is_no_utf8", VALID_KIND, b"\xff\xfe body", signature(b"\xff\xfe body"))

check("a_signature_of_another_secret", INVALID, BODY, signature(BODY, "another-secret"))
check("a_tampered_body", INVALID, BODY.replace("Hello there", "Send money"), VALID)
check("a_body_and_a_newline", INVALID, BODY + "\n", VALID)
check("an_empty_signature", INVALID, BODY, "")
check("a_signature_without_its_padding", MALFORMED, BODY, VALID.rstrip("="))
check("a_signature_and_a_space", MALFORMED, BODY, VALID + " ")
check("a_signature_in_hexadecimal", MALFORMED, BODY, base64.b64decode(VALID).hex())
check("a_signature_beyond_ascii", MALFORMED, BODY, VALID[:-2] + "é=")
check("no_signature", MALFORMED, BODY, None)
check("no_webhook_secret", ERROR, BODY, VALID, config=CONFIG)
check(
    "an_empty_webhook_secret",
    ERROR,
    BODY,
    signature(BODY, ""),
    config={**CONFIG, "webhook_secret": ""},
)

annotate(
    CASES,
    "questioned",
    {
        "a_valid_signature_and_any_timestamp": (
            "A difference to decide: the timestamp is not read, so a signed body can be "
            "replayed at any time."
        ),
        "an_empty_webhook_secret": (
            "A difference to decide: an empty webhook_secret is refused as if none were "
            "configured (ValueError)."
        ),
    },
)
