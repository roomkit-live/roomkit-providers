"""The keys, channels and relay events of the Buzz capture
(``generate_buzz_cases.py``): fixed test data, the same at every run.

The keys are made for the capture: each secret is the SHA-256 of a label
(``secret_of``), so a reader can make them again, and none is anyone's. The
owner's attestation of the agent (NIP-OA ``auth`` tags) was computed once with
``buzzkit.compute_auth_tag``, whose signature draws random data, and is
written here as it came; the module checks it with
``buzzkit.verify_auth_tag`` when it is loaded.

The events the fake relay sends a source are signed here, not by buzzkit:
buzzkit's builders stamp the machine's clock, and a case needs events whose
``created_at`` it chooses (an owner command before the source started, one
after). ``signed`` signs as BIP-340 does (the specification's reference
algorithm, in integers), with no auxiliary randomness, so an event and its
signature are the same at every run; each is checked with
``buzzkit._native.verify_event`` before it is used.
"""

from __future__ import annotations

import hashlib
import json
from typing import Any

from buzzkit import _native
from wire_capture import NOW

# -- The keys ----------------------------------------------------------------------------


def secret_of(label: str) -> str:
    """The hex secret of a test key: the SHA-256 of its label."""
    return hashlib.sha256(f"roomkit-providers buzz capture: {label}".encode()).hexdigest()


AGENT_SECRET = secret_of("agent")
OWNER_SECRET = secret_of("owner")
PERSON_SECRET = secret_of("person")
STRANGER_SECRET = secret_of("stranger")

# -- BIP-340, the reference algorithm ------------------------------------------------------

_P = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEFFFFFC2F
_N = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141
_G = (
    0x79BE667EF9DCBBAC55A06295CE870B07029BFCDB2DCE28D959F2815B16F81798,
    0x483ADA7726A3C4655DA4FBFC0E1108A8FD17B448A68554199C47D08FFB10D4B8,
)

Point = tuple[int, int] | None


def _add(first: Point, second: Point) -> Point:
    if first is None:
        return second
    if second is None:
        return first
    if first[0] == second[0] and first[1] != second[1]:
        return None
    if first == second:
        slope = 3 * first[0] * first[0] * pow(2 * first[1], _P - 2, _P) % _P
    else:
        slope = (second[1] - first[1]) * pow(second[0] - first[0], _P - 2, _P) % _P
    x = (slope * slope - first[0] - second[0]) % _P
    return x, (slope * (first[0] - x) - first[1]) % _P


def _times(point: Point, scalar: int) -> Point:
    result: Point = None
    for bit in range(256):
        if (scalar >> bit) & 1:
            result = _add(result, point)
        point = _add(point, point)
    return result


def _tagged(tag: str, data: bytes) -> bytes:
    prefix = hashlib.sha256(tag.encode()).digest()
    return hashlib.sha256(prefix + prefix + data).digest()


def _x_bytes(point: Point) -> bytes:
    if point is None:
        raise AssertionError("the point at infinity has no x")
    return point[0].to_bytes(32, "big")


def public_key(secret: str) -> str:
    """The x-only public key of ``secret``, in hex."""
    return _x_bytes(_times(_G, int(secret, 16))).hex()


def schnorr(message: bytes, secret: str) -> str:
    """BIP-340's signature of the 32 bytes ``message``, its auxiliary
    randomness 32 zero bytes."""
    scalar = int(secret, 16)
    point = _times(_G, scalar)
    if point is None:
        raise AssertionError("a secret of zero")
    key = scalar if point[1] % 2 == 0 else _N - scalar
    masked = (key ^ int.from_bytes(_tagged("BIP0340/aux", bytes(32)), "big")).to_bytes(32, "big")
    nonce = int.from_bytes(_tagged("BIP0340/nonce", masked + _x_bytes(point) + message), "big")
    nonce %= _N
    commitment = _times(_G, nonce)
    if commitment is None:
        raise AssertionError("a nonce of zero")
    if commitment[1] % 2:
        nonce = _N - nonce
    challenge = _tagged("BIP0340/challenge", _x_bytes(commitment) + _x_bytes(point) + message)
    answer = (nonce + int.from_bytes(challenge, "big") * key) % _N
    return (_x_bytes(commitment) + answer.to_bytes(32, "big")).hex()


# -- Events ------------------------------------------------------------------------------


def event_id(event: dict[str, Any]) -> str:
    """NIP-01's id of ``event``: the SHA-256 of its serialized fields."""
    fields = [0, event["pubkey"], event["created_at"], event["kind"], event["tags"]]
    serialized = json.dumps([*fields, event["content"]], separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(serialized.encode()).hexdigest()


def verifies(event: dict[str, Any]) -> bool:
    """Whether buzzkit finds ``event``'s id and signature right."""
    return bool(_native.verify_event(json.dumps(event)))


def signed(
    secret: str,
    kind: int,
    tags: list[list[str]],
    content: str,
    created_at: int,
) -> dict[str, Any]:
    """The event of these fields, signed by ``secret``, checked by
    buzzkit."""
    event: dict[str, Any] = {
        "pubkey": public_key(secret),
        "created_at": created_at,
        "kind": kind,
        "tags": tags,
        "content": content,
    }
    event = {"id": event_id(event), **event}
    event["sig"] = schnorr(bytes.fromhex(event["id"]), secret)
    if not verifies(event):
        raise AssertionError(f"buzzkit does not verify the event signed here: {event}")
    return event


def forged(event: dict[str, Any], content: str) -> dict[str, Any]:
    """``event`` with another content, its id made again from its fields and
    its signature kept: the id is right, the signature is not."""
    changed = {**event, "content": content}
    changed["id"] = event_id(changed)
    if verifies(changed):
        raise AssertionError("a forged event verifies")
    return changed


# -- Who and where -----------------------------------------------------------------------

AGENT = public_key(AGENT_SECRET)
OWNER = public_key(OWNER_SECRET)
PERSON = public_key(PERSON_SECRET)
STRANGER = public_key(STRANGER_SECRET)

for _secret, _public in (
    (AGENT_SECRET, AGENT),
    (OWNER_SECRET, OWNER),
    (PERSON_SECRET, PERSON),
    (STRANGER_SECRET, STRANGER),
):
    if _native.pubkey_from_secret(_secret)[1] != _public:
        raise AssertionError("buzzkit derives another public key")

# The owner's attestation of the agent, with no conditions; the same owner's
# attestation of another key (the stranger), which does not verify for the
# agent.
AUTH_TAG = (
    '["auth","203787343cd914801198735d33957999371b2c27b4d27c59dc78619f1ebf065d","",'
    '"48384a5c137cba5b84d49228dfa961b7e336f0f6d643e918e34009e57ce9b4a4ed2c453efd22bde1022df8b0'
    '7755625a6787e78d2a0cb6de3f7d84dda60ce048"]'
)
FOREIGN_AUTH_TAG = (
    '["auth","203787343cd914801198735d33957999371b2c27b4d27c59dc78619f1ebf065d","",'
    '"370a29d029ab299d6a2809c4ced58ce3c245d5ff4aa4949d5722580912da1a9ab8aa5363d8f586fba1ac7d6c'
    '6116197e3b6f56a27f7d6803cefa3f2358b060dc"]'
)
if _native.verify_auth_tag(AUTH_TAG, AGENT) != OWNER:
    raise AssertionError("the owner's attestation of the agent does not verify")
if _native.verify_auth_tag(FOREIGN_AUTH_TAG, STRANGER) != OWNER:
    raise AssertionError("the owner's attestation of the stranger does not verify")

# The relay channel a source follows and a provider posts to, and another.
CHANNEL = "6f1c2b9e-4d3a-4f5b-8c7d-0e1f2a3b4c5d"
OTHER_CHANNEL = "0b3d5f7a-9c1e-4a2b-8d4f-6e8a0c2e4f6a"

# The ids of events a case names without the fake sending them: a message
# a reply answers, the root of its thread, a reaction of the agent's.
EARLIER = hashlib.sha256(b"roomkit-providers buzz capture: an earlier message").hexdigest()
ROOT = hashlib.sha256(b"roomkit-providers buzz capture: a thread's root").hexdigest()
OWN_REACTION = hashlib.sha256(b"roomkit-providers buzz capture: a reaction").hexdigest()

# The instant the source's clock reads (the fixture's clock), in seconds.
STARTED = int(NOW)


def message(
    secret: str,
    content: str,
    at: int,
    *,
    tags: list[list[str]] | None = None,
    channel: str | None = CHANNEL,
) -> dict[str, Any]:
    """A chat message (kind 9) ``at`` seconds after the source started, in
    ``channel`` (no ``h`` tag for ``None``), ``tags`` after its ``h``."""
    written = [["h", channel]] if channel is not None else []
    return signed(secret, 9, written + (tags or []), content, STARTED + at)


def command(secret: str, content: str, at: int, *, mentions: str | None = AGENT) -> dict[str, Any]:
    """A message that mentions ``mentions`` (a ``p`` tag), as an owner's
    command does."""
    tags = [["p", mentions]] if mentions is not None else []
    return message(secret, content, at, tags=tags)


def reaction(secret: str, emoji: str, target: str, at: int) -> dict[str, Any]:
    """A reaction (kind 7) to ``target``, as buzzkit builds one."""
    return signed(secret, 7, [["e", target]], emoji, STARTED + at)


def deletion(secret: str, target: str, at: int) -> dict[str, Any]:
    """A deletion (kind 5) of ``target``, as buzzkit retracts a reaction."""
    return signed(secret, 5, [["e", target]], "", STARTED + at)
