"""The signature cases ``generate_twilio_sms_cases.py`` runs on RoomKit's Python
Twilio SMS provider: what its ``verify_signature`` decides of a webhook's
``X-Twilio-Signature``.

Twilio signs the URL it called followed by every POST parameter, sorted by
name, each name and value written one after the other; the signature is the
HMAC-SHA1 of that text keyed by the account's auth token, in base64. A
parameter sent more than once is signed with each of its distinct values,
sorted, as Twilio's own validator (``twilio.request_validator``) computes it.
The signatures here are computed by this file, with the configuration's
placeholder token or another one.
"""

from __future__ import annotations

import base64
import hashlib
import hmac
from urllib.parse import urlencode

from sms_capture import VERIFY, signed
from twilio_sms_cases import CONFIG
from wire_capture import KEY, Case, annotate, registrar

CASES: list[Case] = []
case = registrar(CASES)

OTHER_TOKEN = "placeholder-another-token"
URL = "https://hooks.example.com/sms/inbound"

# A webhook of an inbound message, in the order Twilio posts it.
FORM = [
    ("ToCountry", "CA"),
    ("ToState", "QC"),
    ("SmsMessageSid", "SM0001"),
    ("NumMedia", "0"),
    ("ToCity", "MONTREAL"),
    ("FromZip", ""),
    ("SmsSid", "SM0001"),
    ("FromState", "QC"),
    ("SmsStatus", "received"),
    ("FromCity", "MONTREAL"),
    ("Body", "Hello there"),
    ("FromCountry", "CA"),
    ("To", "+15145551234"),
    ("ToZip", ""),
    ("NumSegments", "1"),
    ("MessageSid", "SM0001"),
    ("AccountSid", CONFIG["account_sid"]),
    ("From", "+15145559999"),
    ("ApiVersion", "2010-04-01"),
]


def signature(url: str, pairs: list[tuple[str, str]], token: str = KEY) -> str:
    """Twilio's signature of a request to ``url`` whose parameters are
    ``pairs``, decoded."""
    signed_text = url
    for name in sorted({name for name, _ in pairs}):
        for value in sorted({value for named, value in pairs if named == name}):
            signed_text += name + value
    digest = hmac.new(token.encode(), signed_text.encode("utf-8"), hashlib.sha1).digest()
    return base64.b64encode(digest).decode("ascii")


def form(pairs: list[tuple[str, str]]) -> str:
    """The body Twilio posts of ``pairs``."""
    return urlencode(pairs)


def check(name: str, kinds: str, body: str | bytes, sig: str | None, **more: object) -> None:
    more.setdefault("url", URL)
    case(name, kinds, VERIFY, CONFIG, signed(body, sig, more.pop("timestamp", None), **more))


VALID = signature(URL, FORM)
VALID_KIND = "signature valid"
INVALID = "signature invalid"
MALFORMED = "signature malformed"

check("a_valid_signature", VALID_KIND, form(FORM), VALID)
check("a_valid_signature_and_a_timestamp", VALID_KIND, form(FORM), VALID, timestamp="1767225600")
check("parameters_in_sorted_order", VALID_KIND, form(sorted(FORM)), VALID)
QUERY_URL = URL + "?tenant=acme&x=1"
check(
    "a_url_with_a_query",
    VALID_KIND,
    form(FORM),
    signature(QUERY_URL, FORM),
    url=QUERY_URL,
)
ESCAPED = [("Body", "Héllo wörld & a+b=c 100% ✓"), ("From", "+15145559999")]
check("values_a_form_escapes", VALID_KIND, form(ESCAPED), signature(URL, ESCAPED))
SPACES = [("Body", "two  spaces"), ("From", "+15145559999")]
check(
    "spaces_written_as_percent_20",
    VALID_KIND,
    "Body=two%20%20spaces&From=%2B15145559999",
    signature(URL, SPACES),
)
EMPTY_VALUE = [("Body", ""), ("From", "+15145559999")]
check("an_empty_value", VALID_KIND, form(EMPTY_VALUE), signature(URL, EMPTY_VALUE))
check(
    "a_pair_without_an_equals_sign",
    VALID_KIND,
    "Flag&" + form(EMPTY_VALUE),
    signature(URL, EMPTY_VALUE),
)
CASED = [("body", "lower"), ("Body", "upper"), ("From", "+15145559999")]
check("names_that_differ_in_case", VALID_KIND, form(CASED), signature(URL, CASED))
check("an_empty_body", VALID_KIND, "", signature(URL, []))
REPEATED = [("Tag", "b"), ("Tag", "a"), ("From", "+15145559999")]
check(
    "a_repeated_parameter_signed_as_twilio_does",
    INVALID,
    form(REPEATED),
    signature(URL, REPEATED),
)
check(
    "a_repeated_parameter_signed_with_its_last_value",
    VALID_KIND,
    form(REPEATED),
    signature(URL, [("Tag", "a"), ("From", "+15145559999")]),
)
ENCODED_NAME = [("Media Url", "x"), ("From", "+15145559999")]
check(
    "a_name_a_form_escapes",
    INVALID,
    form(ENCODED_NAME),
    signature(URL, ENCODED_NAME),
)
JSON_URL = URL + "?bodySHA256=0000"
check(
    "a_json_body_and_the_signature_of_its_url",
    VALID_KIND,
    '{"Body": "Hello there", "From": "+15145559999"}',
    signature(JSON_URL, []),
    url=JSON_URL,
)
check(
    "another_json_body_and_the_same_signature",
    VALID_KIND,
    '{"Body": "Send me the money", "From": "+15145550000"}',
    signature(JSON_URL, []),
    url=JSON_URL,
)

# -- What does not verify ------------------------------------------------------------------

check("a_signature_of_another_token", INVALID, form(FORM), signature(URL, FORM, OTHER_TOKEN))
TAMPERED = [(name, "Send me the money" if name == "Body" else value) for name, value in FORM]
check("a_tampered_body", INVALID, form(TAMPERED), VALID)
check(
    "an_added_parameter",
    INVALID,
    form([*FORM, ("Extra", "1")]),
    VALID,
)
check("another_url", INVALID, form(FORM), VALID, url="https://hooks.example.com/sms/other")
check("the_url_over_http", INVALID, form(FORM), VALID, url=URL.replace("https:", "http:"))
check(
    "the_url_with_its_port",
    INVALID,
    form(FORM),
    VALID,
    url="https://hooks.example.com:443/sms/inbound",
)
check("the_url_and_a_slash", INVALID, form(FORM), VALID, url=URL + "/")
check("no_url", INVALID, form(FORM), VALID, url=None)
check("an_empty_url", INVALID, form(FORM), VALID, url="")
check("an_empty_signature", INVALID, form(FORM), "")
check("no_signature", INVALID, form(FORM), None)
check("a_signature_without_its_padding", MALFORMED, form(FORM), VALID.rstrip("="))
check("a_signature_and_a_space", MALFORMED, form(FORM), " " + VALID)
check("a_signature_in_lower_case", MALFORMED, form(FORM), VALID.lower())
check("a_body_that_is_no_utf8", MALFORMED, b"Body=caf\xe9&From=%2B15145559999", VALID)
check("a_signature_beyond_ascii", MALFORMED, form(FORM), VALID[:-2] + "é=")

annotate(
    CASES,
    "note",
    {
        "a_pair_without_an_equals_sign": (
            "The signature leaves the pair out, as Python reads the body; Twilio's validator, "
            "given the pairs parse_qsl(keep_blank_values=True) reads, signs it with an empty "
            "value."
        ),
        "a_repeated_parameter_signed_with_its_last_value": (
            "The signature is of the last value alone, as Python reads the body; Twilio's "
            "validator does not take it."
        ),
    },
)
annotate(
    CASES,
    "questioned",
    {
        "a_signature_beyond_ascii": (
            "A possible defect: a signature header with a character beyond ASCII raises "
            "TypeError out of verify_signature (hmac.compare_digest), where every other bad "
            "signature answers false."
        ),
        "another_json_body_and_the_same_signature": (
            "A possible defect: a body with no form pair is not covered by the signature, and "
            "the bodySHA256 parameter Twilio signs a JSON body with is not checked: any JSON "
            "body verifies with the signature of its URL."
        ),
        "a_repeated_parameter_signed_as_twilio_does": (
            "A possible defect: a parameter sent more than once is read as its last value, "
            "where Twilio signs each of its values: Twilio's signature does not verify."
        ),
        "a_name_a_form_escapes": (
            "A difference to decide: a parameter's name is signed as it is written in the "
            "body, percent-encoded, where its value is decoded."
        ),
        "the_url_with_its_port": (
            "A difference to decide: the URL is signed as given; Twilio's own validator also "
            "tries it with and without its default port."
        ),
    },
)
