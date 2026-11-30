"""The signature cases ``generate_messenger_cases.py`` runs on RoomKit's
Python Facebook Messenger provider: what ``verify_signature(payload,
signature)`` decides of a webhook's body and its ``X-Hub-Signature-256``,
``sha256=`` then the HMAC-SHA256 of the body keyed by the app secret, in
hexadecimal; and what it raises without an app secret.
"""

from __future__ import annotations

import base64
import hashlib
import hmac
import json
from typing import Any

from messenger_cases import CONFIG, KEY
from sms_capture import VERIFY
from wire_capture import Case, annotate, registrar

CASES: list[Case] = []
case = registrar(CASES)

SECRET = CONFIG["app_secret"]
BODY = json.dumps(
    {
        "object": "page",
        "entry": [{"id": "1", "time": 1, "messaging": [{"message": {"mid": "m", "text": "Hi"}}]}],
    }
)


def signed(body: str | bytes, secret: str = SECRET) -> str:
    """``X-Hub-Signature-256`` as Facebook writes it of `body`."""
    data = body.encode() if isinstance(body, str) else body
    return "sha256=" + hmac.new(secret.encode(), data, hashlib.sha256).hexdigest()


def request(payload: str | bytes, signature: str) -> dict[str, Any]:
    """What ``verify_signature`` is passed: the body as it arrived (its text,
    or its bytes in base64 where it is no UTF-8) and the signature."""

    data = payload.encode() if isinstance(payload, str) else payload
    try:
        body: dict[str, str] = {"text": data.decode("utf-8")}
    except UnicodeDecodeError:
        body = {"base64": base64.b64encode(data).decode("ascii")}
    return {"payload": body, "signature": signature}


def check(name: str, kinds: str, payload: str | bytes, signature: str, config: Any = None) -> None:
    case(name, kinds, VERIFY, CONFIG if config is None else config, request(payload, signature))


VALID = "signature valid"
WRONG = "signature wrong"
ERROR = "signature error"

check("a_valid_signature", VALID, BODY, signed(BODY))
check("an_empty_body", VALID, "", signed(""))
check("a_body_that_is_no_utf8", VALID, b"\xff\xfe", signed(b"\xff\xfe"))
check("a_tampered_body", WRONG, BODY + " ", signed(BODY))
check("another_secret", WRONG, BODY, signed(BODY, "another-secret"))
check("no_prefix", WRONG, BODY, signed(BODY).removeprefix("sha256="))
check("a_sha1_prefix", WRONG, BODY, signed(BODY).replace("sha256=", "sha1="))
check("the_prefix_alone", WRONG, BODY, "sha256=")
check("an_empty_signature", WRONG, BODY, "")
check("hexadecimal_in_capitals", WRONG, BODY, "sha256=" + signed(BODY)[7:].upper())
check("a_prefix_in_capitals", WRONG, BODY, "SHA256=" + signed(BODY)[7:])
check("a_signature_beyond_ascii", ERROR, BODY, "sha256=é" + signed(BODY)[8:])
check("no_app_secret", ERROR, BODY, signed(BODY), {"page_access_token": KEY})
check("an_empty_app_secret", ERROR, BODY, signed(BODY, ""), {**CONFIG, "app_secret": ""})

annotate(
    CASES,
    "questioned",
    {
        "a_signature_beyond_ascii": (
            "A possible defect: a signature with a character beyond ASCII raises TypeError "
            "out of hmac.compare_digest, where every other bad signature is false."
        ),
        "hexadecimal_in_capitals": (
            "A difference to decide: the digest is compared in lower case alone, as Facebook "
            "writes it."
        ),
    },
)
