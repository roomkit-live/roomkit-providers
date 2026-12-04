"""The signature cases ``generate_teams_cases.py`` runs on RoomKit's Python
``BotFrameworkTeamsProvider.verify_signature``: what it decides of a
request's ``Authorization`` token and body, the Bot Framework's and the
Emulator's tokens, the keys Microsoft publishes, and the claims PyJWT reads.

Each case serves its own documents in place of Microsoft's (the OpenID
configurations and the JWKS they name) and is decided at one instant,
``NOW``. The tokens are signed with test-only keys the Teams crate's
fixtures hold, never a key of any bot: two runs write the same bytes.
"""

from __future__ import annotations

import base64
import json
from pathlib import Path
from typing import Any

import jwt
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec, padding
from jwt.algorithms import ECAlgorithm, RSAAlgorithm
from wire_capture import Case, registrar

CASES: list[Case] = []
case = registrar(CASES)

# 2026-01-01T00:00:00Z: the instant every case is decided at.
NOW = 1767225600
APP = "app-1"
SERVICE_URL = "https://smba.trafficmanager.net/emea/"
CHANNEL = "https://api.botframework.com"
EMULATOR = "https://sts.windows.net/d6d49420-f39b-4df7-a1dc-d59a935871db/"
CHANNEL_CONFIGURATION = "https://login.botframework.com/v1/.well-known/openidconfiguration"
EMULATOR_CONFIGURATION = (
    "https://login.microsoftonline.com/common/v2.0/.well-known/openid-configuration"
)
CHANNEL_KEYS = "https://login.botframework.com/v1/.well-known/keys"
EMULATOR_KEYS = "https://login.microsoftonline.com/common/discovery/v2.0/keys"

FIXTURES = Path(__file__).resolve().parent.parent / "crates/roomkit-providers-teams/tests/fixtures"


def test_key(name: str) -> Any:
    """The test-only private key ``FIXTURES`` holds as ``name`` (PKCS #8, DER)."""
    return serialization.load_der_private_key((FIXTURES / name).read_bytes(), password=None)


# Two RSA keys of 2048 bits, one of 1024, and one on the P-256 curve.
KEY = test_key("test-only-rsa-pkcs8.der")
OTHER = test_key("test-only-rsa-other-pkcs8.der")
SHORT = test_key("test-only-rsa-1024-pkcs8.der")
CURVE = test_key("test-only-ec-p256-pkcs8.der")


def published(key: Any, kid: str, **fields: Any) -> dict[str, Any]:
    """The public half of ``key`` as a JWKS writes it, ``fields`` added."""
    algorithm = ECAlgorithm if isinstance(key, ec.EllipticCurvePrivateKey) else RSAAlgorithm
    written = json.loads(algorithm.to_jwk(key.public_key()))
    return {**written, "kid": kid, "use": "sig", **fields}


JWKS = {
    "keys": [
        published(KEY, "k1", endorsements=["msteams"]),
        published(KEY, "k2", endorsements=["webchat"]),
        published(KEY, "k3"),
        published(KEY, "k4", endorsements="msteams,webchat"),
        published(KEY, "k5", alg="RS384"),
        published(CURVE, "k6"),
        published(SHORT, "k7"),
        {**published(KEY, "k8"), "kty": None},
        {**json.loads(RSAAlgorithm.to_jwk(KEY)), "kid": "k10", "use": "sig"},
        published(KEY, "k11", alg="HS256"),
    ]
}


def documents(**replaced: Any) -> dict[str, Any]:
    """Microsoft's documents as a case serves them, ``replaced`` by URL
    name (``channel_keys``...), one given ``None`` left out."""
    served = {
        "channel_configuration": {"issuer": CHANNEL, "jwks_uri": CHANNEL_KEYS},
        "emulator_configuration": {"issuer": "https://login.microsoftonline.com/{tenantid}/v2.0", "jwks_uri": EMULATOR_KEYS},
        "channel_keys": JWKS,
        "emulator_keys": JWKS,
    }
    served.update(replaced)
    urls = {
        "channel_configuration": CHANNEL_CONFIGURATION,
        "emulator_configuration": EMULATOR_CONFIGURATION,
        "channel_keys": CHANNEL_KEYS,
        "emulator_keys": EMULATOR_KEYS,
    }
    return {urls[name]: document for name, document in served.items() if document is not None}


def claims(**fields: Any) -> dict[str, Any]:
    """A channel token's claims for the bot, ``fields`` replaced, one given
    ``None`` left out."""
    written = {"iss": CHANNEL, "aud": APP, "exp": NOW + 600, "nbf": NOW - 300, "serviceurl": SERVICE_URL, **fields}
    return {name: value for name, value in written.items() if value is not None}


def emulator(**fields: Any) -> dict[str, Any]:
    """An Emulator token's claims for the bot."""
    return claims(**{"iss": EMULATOR, "serviceurl": None, "ver": "1.0", "appid": APP, **fields})


def token(written: dict[str, Any], kid: str | None = "k1", key: Any = KEY, algorithm: str = "RS256", **header: Any) -> str:
    headers = {"kid": kid, **header} if kid is not None else header
    return jwt.encode(written, key, algorithm=algorithm, headers=headers)


def body(service_url: Any = SERVICE_URL, channel: Any = "msteams", **fields: Any) -> dict[str, str]:
    """A message activity's body as it arrived, its text."""
    activity = {"type": "message", "id": "1767225600000", "channelId": channel, "serviceUrl": service_url, **fields}
    activity = {name: value for name, value in activity.items() if value is not None}
    return {"text": json.dumps(activity)}


def decided(
    name: str,
    kinds: str,
    authorization: str,
    payload: dict[str, str] | None = None,
    served: dict[str, Any] | None = None,
    config: dict[str, Any] | None = None,
) -> None:
    case(
        name,
        kinds,
        "verify_signature",
        config or {"app_id": APP, "app_password": "<config secret>", "tenant_id": "tenant-1"},
        {
            "payload": payload or body(),
            "signature": authorization,
            "now": NOW,
            "documents": served if served is not None else documents(),
        },
    )


def signed_under(written: dict[str, Any], alg: str) -> str:
    """A token whose header names ``alg`` but whose signature is RS256's,
    by the published key k1."""

    def segment(data: bytes) -> str:
        return base64.urlsafe_b64encode(data).decode().rstrip("=")

    header = json.dumps({"alg": alg, "kid": "k1", "typ": "JWT"}).encode()
    signing_input = f"{segment(header)}.{segment(json.dumps(written).encode())}"
    signature = KEY.sign(signing_input.encode(), padding.PKCS1v15(), hashes.SHA256())
    return f"{signing_input}.{segment(signature)}"


def bearer(written: dict[str, Any], **signed: Any) -> str:
    return f"Bearer {token(written, **signed)}"


ACCEPTED = "signature accepted"
REFUSED = "signature refused"
CLAIMS = "signature claims"
KEYS = "signature keys"
MALFORMED = "signature malformed"

# -- The adapter's verdicts (the matrix of RoomKit's test_teams_webhook) ----------------

decided("a_channel_token", ACCEPTED, bearer(claims()))
decided("a_bare_token", ACCEPTED, token(claims()))
decided("a_service_url_not_the_body_s", REFUSED, bearer(claims()), body("https://attacker.example/"))
decided("no_service_url_claim", REFUSED, bearer(claims(serviceurl=None)))
decided("no_service_url_on_either_side", ACCEPTED, bearer(claims(serviceurl=None)), body(None))
decided("a_key_endorsed_for_another_channel", REFUSED, bearer(claims(), kid="k2"))
decided("a_key_without_endorsements", ACCEPTED, bearer(claims(), kid="k3"))
decided("endorsements_written_as_one_text", ACCEPTED, bearer(claims(), kid="k4"))
decided("no_channel_in_the_body", ACCEPTED, bearer(claims(), kid="k2"), body(channel=None))
decided("a_channel_that_is_no_text", REFUSED, bearer(claims()), body(channel=5))
decided("expired_within_the_clock_tolerance", ACCEPTED, bearer(claims(exp=NOW - 120)))
decided("expired", REFUSED, bearer(claims(exp=NOW - 300)))
decided("expired_a_second_short_of_the_tolerance", ACCEPTED, bearer(claims(exp=NOW - 299)))
decided("another_bot_s_audience", REFUSED, bearer(claims(aud="app-2")))
decided("an_audience_list", REFUSED, bearer(claims(aud=[APP])))
decided("an_unknown_issuer", REFUSED, bearer(claims(iss="https://issuer.example")))
decided("the_configured_tenant_s_issuer", REFUSED, bearer(claims(iss="https://sts.windows.net/tenant-1/")))
decided("a_channel_token_with_a_version", ACCEPTED, bearer(claims(ver="1.0", appid=APP)))
decided("a_skill_s_token", REFUSED, bearer(claims(ver="1.0", appid="app-2")))
decided("an_emulator_token", ACCEPTED, bearer(emulator()))
decided("an_emulator_token_without_audience", ACCEPTED, bearer(emulator(aud=None)))
decided("an_emulator_token_version_2", ACCEPTED, bearer(emulator(ver="2.0", appid=None, azp=APP)))
decided("an_emulator_token_for_another_app", REFUSED, bearer(emulator(appid="app-2")))
decided("an_emulator_token_for_another_bot", REFUSED, bearer(emulator(aud="app-2")))
decided("an_anonymous_skill", REFUSED, bearer(emulator(appid="AnonymousSkill")))
decided("an_emulator_token_without_version", REFUSED, bearer(emulator(ver=None)))
decided("an_emulator_token_of_an_unknown_version", REFUSED, bearer(emulator(ver="3.0")))
decided("an_emulator_token_and_a_key_endorsed_elsewhere", REFUSED, bearer(emulator(), kid="k2"))

# -- The claims PyJWT reads -------------------------------------------------------------

decided("expiry_a_fraction_truncated_to_the_limit", REFUSED, bearer(claims(exp=NOW - 299.9)))
decided("expiry_a_numeric_text", ACCEPTED, bearer(claims(exp=str(NOW + 600))))
decided("expiry_a_text", REFUSED, bearer(claims(exp="soon")))
decided("expiry_true", REFUSED, bearer(claims(exp=True)))
decided("no_expiry", ACCEPTED, bearer(claims(exp=None)))
decided("not_before_within_the_tolerance", ACCEPTED, bearer(claims(nbf=NOW + 299)))
decided("not_before_past_the_tolerance", REFUSED, bearer(claims(nbf=NOW + 301)))
decided("issued_past_the_tolerance", REFUSED, bearer(claims(iat=NOW + 301)))
decided("issued_now", ACCEPTED, bearer(claims(iat=NOW)))
decided("issued_at_a_text", REFUSED, bearer(claims(iat="now")))
decided("a_subject_that_is_no_text", REFUSED, bearer(claims(sub=42)))
decided("a_subject", ACCEPTED, bearer(claims(sub="29:bot")))
decided("a_token_id_that_is_no_text", REFUSED, bearer(claims(jti=7)))
decided("signed_with_rs512", REFUSED, bearer(claims(), algorithm="RS512"))
decided("signed_with_another_key", REFUSED, bearer(claims(), key=OTHER))
decided("an_rs256_signature_under_another_alg", REFUSED, "Bearer " + signed_under(claims(), "PS256"))
decided("an_rs256_signature_under_its_own_alg", ACCEPTED, "Bearer " + signed_under(claims(), "RS256"))

# -- The keys Microsoft publishes -------------------------------------------------------

decided("a_key_id_not_published", REFUSED, bearer(claims(), kid="k9"))
decided("no_key_id", REFUSED, bearer(claims(), kid=None))
decided("a_key_of_another_algorithm", ACCEPTED, bearer(claims(), kid="k5"))
decided("an_elliptic_curve_key", REFUSED, bearer(claims(), kid="k6"))
decided("a_key_without_type", REFUSED, bearer(claims(), kid="k8"))
decided("a_1024_bit_key", ACCEPTED, bearer(claims(), kid="k7", key=SHORT))
decided("a_private_key_published", REFUSED, bearer(claims(), kid="k10"))
decided("a_key_of_a_symmetric_algorithm", REFUSED, bearer(claims(), kid="k11"))
decided("a_configuration_without_jwks_uri", REFUSED, bearer(claims()), served=documents(channel_configuration={"issuer": CHANNEL}))
decided("a_jwks_without_keys", REFUSED, bearer(claims()), served=documents(channel_keys={"keys": []}))
decided("no_document_served", REFUSED, bearer(claims()), served={})

# -- What is no token or no activity ----------------------------------------------------

decided("an_empty_header", REFUSED, "")
decided("bearer_alone", REFUSED, "Bearer ")
decided("not_a_token", REFUSED, "Bearer not.a.token")
decided("two_segments", REFUSED, "Bearer " + ".".join(token(claims()).split(".")[:2]))
decided("a_signature_altered", REFUSED, "Bearer " + token(claims())[:-4] + "AAAA")
decided("a_payload_that_is_a_list", REFUSED, "Bearer " + ".".join([
    base64.urlsafe_b64encode(json.dumps({"alg": "RS256", "kid": "k1"}).encode()).decode().rstrip("="),
    base64.urlsafe_b64encode(b"[1]").decode().rstrip("="),
    "c2ln",
]))
decided("a_body_that_is_no_json", REFUSED, bearer(claims()), {"text": "not json"})
decided("a_body_that_is_a_list", REFUSED, bearer(claims()), {"text": "[]"})
decided("a_body_of_invalid_utf8", REFUSED, bearer(claims()), {"base64": base64.b64encode(b"\xff\xfe").decode()})
