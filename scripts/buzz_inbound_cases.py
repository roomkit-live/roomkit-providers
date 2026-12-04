"""The inbound cases ``generate_buzz_cases.py`` runs on RoomKit's Python
``BuzzRelaySource`` and its readers:

- ``session``: what a started source and the fake relay exchange, by the
  configuration (an ``auth_tag`` or none, ``auto_join``,
  ``announce_presence``, ``leave_on_stop``, the subscription's kinds, the
  relay URL's form) and by the relay's answers to the join and the
  presence; the presence heartbeat; the stop;
- ``relay_events``: what the source does with each event the relay sends:
  the message it emits through its default parser, the reaction it hands
  ``on_event``, the owner command it obeys, hands ``on_owner_command`` or
  lets through as a message, and the events it drops, among them an event
  whose id or signature does not verify;
- ``connection``: what the source does when the relay refuses, closes or
  drops a connection, before and after NIP-42's AUTH: its statuses, its
  reconnections and their backoff;
- ``redirect``: the upgrade redirected (websockets follows 300, 301, 302,
  303, 307 and 308 with a ``Location``, an absolute or a relative one, to
  another port, from ``ws`` to ``wss``), and what it does not follow: a
  redirect from ``wss`` to ``ws``, to a scheme that is no WebSocket's, past
  websockets' bound (10, or ``WEBSOCKETS_MAX_REDIRECTS``);
- ``proxy``: the relay reached through the proxy the environment names, as
  websockets reads it (``ws_proxy``, ``wss_proxy``, ``socks_proxy``,
  ``https_proxy``, ``http_proxy`` and ``no_proxy``, through ``urllib``):
  the CONNECT, its credentials, the variables it reads and those it does
  not, ``no_proxy``'s matches, a proxy that refuses, closes, is not there,
  does not read, or is a SOCKS one;
- the readers ``parse_buzz_event``, ``parse_buzz_reaction`` and
  ``huddle_announcement_parser`` on events at their edges.

A source case names its configuration (``BuzzConfig``'s keyword arguments),
the source's arguments, and what the fake relay does with each connection
(``buzz_fake.Attempt``); a case of ``redirect`` or ``proxy`` also names the
environment it runs in, and what the fake proxy does with each CONNECT. A
reader case names the reader's arguments.
"""

from __future__ import annotations

import json
from dataclasses import dataclass, field, replace
from typing import Any

from buzz_events import (
    AGENT,
    AGENT_SECRET,
    AUTH_TAG,
    CHANNEL,
    EARLIER,
    FOREIGN_AUTH_TAG,
    OTHER_CHANNEL,
    OWNER,
    OWNER_SECRET,
    PERSON,
    PERSON_SECRET,
    ROOT,
    STARTED,
    command,
    deletion,
    event_id,
    forged,
    message,
    reaction,
    schnorr,
    signed,
)
from buzz_fake import JOIN, PRESENCE, RESETS, SILENT, Attempt, Raw, closing, rejected, writing
from buzz_reach import AUTHORITY_FILE, CLOSES, TUNNEL


@dataclass(frozen=True)
class SourceCase:
    """A source started on the fake relay, driven through its attempts."""

    name: str
    kinds: frozenset[str]
    call: str
    config: dict[str, Any]
    source: dict[str, Any]
    attempts: tuple[Attempt, ...]
    # Who stops the source: the generator ("stop"), once the source sent its
    # AUTH ("stop at the auth") or its join ("stop at the join") on the last
    # connection, or the source itself ("source").
    ends: str = "stop"
    note: str | None = None
    questioned: str | None = None
    # The variables the source's process is given, each naming the fakes'
    # ports by their placeholders; and what the fake proxy does with each
    # CONNECT, in order.
    environment: dict[str, str] = field(default_factory=dict)
    proxy: tuple[str | int, ...] = ()


@dataclass(frozen=True)
class ReaderCase:
    """A reader called on an event."""

    name: str
    kinds: frozenset[str]
    call: str
    arguments: dict[str, Any] = field(default_factory=dict)
    note: str | None = None
    questioned: str | None = None


CASES: list[SourceCase | ReaderCase] = []

RELAY = "ws://127.0.0.1:<port>"
CONFIG: dict[str, Any] = {"relay_url": RELAY, "private_key": AGENT_SECRET}
SOURCE: dict[str, Any] = {
    "channel_id": "buzz",
    "relay_channel_id": CHANNEL,
    "kinds": None,
    "on_event": None,
    "on_owner_command": None,
}


def config(**changes: Any) -> dict[str, Any]:
    return {**CONFIG, **changes}


def source(**changes: Any) -> dict[str, Any]:
    return {**SOURCE, **changes}


def run(
    name: str,
    kinds: str,
    call: str,
    *attempts: Attempt,
    given: dict[str, Any] = CONFIG,
    arguments: dict[str, Any] = SOURCE,
    ends: str = "stop",
    note: str | None = None,
    environment: dict[str, str] | None = None,
    proxy: tuple[str | int, ...] = (),
) -> None:
    CASES.append(
        SourceCase(
            name,
            frozenset(kinds.split()),
            call,
            given,
            arguments,
            attempts or (Attempt(),),
            ends,
            note,
            environment=environment or {},
            proxy=proxy,
        )
    )


def read(name: str, kinds: str, call: str, **arguments: Any) -> None:
    CASES.append(ReaderCase(name, frozenset(kinds.split()), call, arguments))


def questioned(sentences: dict[str, str]) -> None:
    """Write ``sentences``, each under the name of its case, as the case's
    ``questioned``."""
    at = {case.name: index for index, case in enumerate(CASES)}
    for name, sentence in sentences.items():
        CASES[at[name]] = replace(CASES[at[name]], questioned=sentence)


def case_form(
    case: SourceCase | ReaderCase, request: dict[str, Any], expected: dict[str, Any]
) -> dict[str, Any]:
    """A case as the fixture writes it."""
    written: dict[str, Any] = {"name": case.name, "kinds": sorted(case.kinds), "call": case.call}
    for member in ("note", "questioned"):
        if getattr(case, member, None):
            written[member] = getattr(case, member)
    if isinstance(case, SourceCase):
        written["config"] = case.config
        written["ends"] = case.ends
    return {**written, "request": request, "expected": expected}


def live(*events: dict[str, Any], **more: Any) -> Attempt:
    """A connection that settles, then receives ``events``."""
    return Attempt(live=events, **more)


# -- The session -------------------------------------------------------------------------------

SESSION = "session"
run("a_session", SESSION, SESSION)
run("a_session_with_an_auth_tag", SESSION, SESSION, given=config(auth_tag=AUTH_TAG))
run(
    "a_session_with_an_auth_tag_that_does_not_verify",
    SESSION,
    SESSION,
    given=config(auth_tag=FOREIGN_AUTH_TAG),
)
run("a_session_without_auto_join", SESSION, SESSION, given=config(auto_join=False))
run("a_session_without_presence", SESSION, SESSION, given=config(announce_presence=False))
run("a_session_that_leaves_on_stop", SESSION, SESSION, given=config(leave_on_stop=True))
run("a_session_with_on_event", SESSION, SESSION, arguments=source(on_event="record"))
run("a_session_of_chosen_kinds", SESSION, SESSION, arguments=source(kinds=[9, 40003]))
run(
    "a_session_with_on_event_and_chosen_kinds",
    SESSION,
    SESSION,
    arguments=source(kinds=[9], on_event="record"),
)
run("a_session_of_no_kinds", SESSION, SESSION, arguments=source(kinds=[]))
run(
    "a_session_of_no_kinds_with_on_event",
    SESSION,
    SESSION,
    arguments=source(kinds=[], on_event="record"),
)
run("a_session_and_its_heartbeats", SESSION, SESSION, Attempt(beats=2))
run("a_relay_url_and_its_slash", SESSION, SESSION, given=config(relay_url=f"{RELAY}/"))
run("a_relay_url_and_a_path", SESSION, SESSION, given=config(relay_url=f"{RELAY}/relay"))
run(
    "a_relay_url_given_as_http",
    SESSION,
    SESSION,
    given=config(relay_url="http://127.0.0.1:<port>"),
)

ANSWERS = "session answers"
run(
    "a_join_not_accepted",
    ANSWERS,
    SESSION,
    Attempt(answers=((JOIN, rejected("restricted: channel is private")),)),
)
run("a_join_unanswered", ANSWERS, SESSION, Attempt(answers=((JOIN, SILENT),)))
# The relay closes the socket in place of the join's OK: buzzkit fails the
# publication at once (PR #4, 0.3.2), where it waited out its 20 s before.
run(
    "a_join_the_relay_closes_on",
    ANSWERS,
    SESSION,
    Attempt(answers=((JOIN, closing(1011)),)),
    Attempt(),
)
# The same, the connection reset in place of the close: no close frame.
run(
    "a_join_the_relay_resets_on",
    ANSWERS,
    SESSION,
    Attempt(answers=((JOIN, RESETS),)),
    Attempt(),
)
# The same, with a code websockets reads (1014, bad gateway) and with one
# it refuses on the wire (999).
run(
    "a_join_the_relay_closes_on_with_1014",
    ANSWERS,
    SESSION,
    Attempt(answers=((JOIN, closing(1014)),)),
    Attempt(),
)
run(
    "a_join_the_relay_closes_on_with_999",
    ANSWERS,
    SESSION,
    Attempt(answers=((JOIN, closing(999)),)),
    Attempt(),
)


# The join answered by a frame websockets fails the connection on: it
# closes with 1007 where a text is no UTF-8, 1002 where the frame breaks
# the protocol, each in its words.
NOTICE_START = b'["NOTICE","'


def text_frame(payload: bytes, fin: bool = True) -> bytes:
    """A text frame of ``payload``, unmasked, under 126 bytes."""
    return bytes([0x81 if fin else 0x01, len(payload)]) + payload


def answered_by(name: str, frame: bytes) -> None:
    """A join the relay answers with ``frame``, written as it is; then a
    connection more."""
    run(name, ANSWERS, SESSION, Attempt(answers=((JOIN, writing(frame)),)), Attempt())


answered_by("a_join_answered_by_an_invalid_start_byte", text_frame(NOTICE_START + b'\xff"]'))
answered_by(
    "a_join_answered_by_an_invalid_continuation_byte",
    text_frame(NOTICE_START + b'\xe2\x82("]'),
)
answered_by("a_join_answered_by_a_character_cut_short", text_frame(NOTICE_START + b"\xe2\x82"))
answered_by("a_join_answered_in_latin_1", text_frame(NOTICE_START + b'caf\xe9"]'))
answered_by(
    "a_join_answered_by_a_fragmented_text_of_no_utf8",
    text_frame(NOTICE_START, fin=False) + bytes([0x80, 3]) + b'\xff"]',
)
answered_by("a_join_answered_by_a_reserved_opcode", bytes([0x83, 0]))
answered_by(
    "a_join_answered_by_a_masked_frame",
    bytes([0x81, 0x82, 1, 2, 3, 4]) + bytes([ord("[") ^ 1, ord("]") ^ 2]),
)
answered_by("a_join_answered_with_reserved_bits", bytes([0xA1, 2]) + b"[]")
answered_by("a_join_answered_by_a_fragmented_ping", bytes([0x09, 0]))
answered_by("a_join_answered_by_a_ping_too_long", bytes([0x89, 126, 0, 126]) + b"x" * 126)
answered_by("a_join_answered_by_a_stray_continuation", bytes([0x80, 2]) + b"[]")
answered_by(
    "a_join_answered_by_a_text_another_cuts",
    text_frame(b"[", fin=False) + text_frame(b"[]"),
)
answered_by("a_join_answered_by_a_close_too_short", bytes([0x88, 1, 3]))
answered_by("a_join_answered_by_a_close_of_no_utf8", bytes([0x88, 3, 3, 0xE8, 0xFF]))
run(
    "a_presence_not_accepted",
    ANSWERS,
    SESSION,
    Attempt(answers=((PRESENCE, rejected("blocked: presence is off")),)),
)
run("a_presence_unanswered", ANSWERS, SESSION, Attempt(answers=((PRESENCE, SILENT),)))

STOP = "session stop"
run("a_stop_during_the_auth", STOP, SESSION, Attempt(auth=SILENT), ends="stop at the auth")
run(
    "a_stop_during_the_auth_that_leaves_on_stop",
    STOP,
    SESSION,
    Attempt(auth=SILENT),
    given=config(leave_on_stop=True),
    ends="stop at the auth",
)
run(
    "a_stop_during_the_auth_without_presence",
    STOP,
    SESSION,
    Attempt(auth=SILENT),
    given=config(announce_presence=False),
    ends="stop at the auth",
)
run(
    "a_stop_during_the_join",
    STOP,
    SESSION,
    Attempt(answers=((JOIN, SILENT),)),
    ends="stop at the join",
)

# -- A message ---------------------------------------------------------------------------------

TEXT = "inbound message"
EVENTS = "relay_events"
KEEP_OWN = config(ignore_own=False)
read_message = message(PERSON_SECRET, "Hello, is my order shipped?", 5)
run("a_message", TEXT, EVENTS, live(read_message))
run(
    "a_message_beyond_ascii",
    TEXT,
    EVENTS,
    live(message(PERSON_SECRET, "Où est ma commande ? ✓ 📦\nMerci", 6)),
)
run(
    "a_message_from_the_relay_s_history",
    TEXT,
    EVENTS,
    Attempt(stored=(message(PERSON_SECRET, "Before you started", -3600),)),
)
run("the_same_message_twice", TEXT, EVENTS, live(read_message, read_message))
OWN = message(AGENT_SECRET, "Your order has shipped.", 7)
run("the_agent_s_own_message", TEXT, EVENTS, live(OWN))
run("the_agent_s_own_message_kept", TEXT, EVENTS, live(OWN), given=KEEP_OWN)


def in_capitals(event: dict[str, Any]) -> dict[str, Any]:
    """``event`` with its id, author and signature in capitals: the same
    hex, which verifies."""
    return {**event, **{key: event[key].upper() for key in ("id", "pubkey", "sig")}}


run("a_message_in_capitals", TEXT, EVENTS, live(in_capitals(read_message)))
run("the_agent_s_own_message_in_capitals", TEXT, EVENTS, live(in_capitals(OWN)))
run("a_message_with_no_content", TEXT, EVENTS, live(message(PERSON_SECRET, "", 8)))
run(
    "a_message_with_no_channel_tag",
    TEXT,
    EVENTS,
    live(message(PERSON_SECRET, "Hello", 9, channel=None)),
)
run(
    "a_message_of_another_channel",
    TEXT,
    EVENTS,
    live(message(PERSON_SECRET, "Hello", 10, channel=OTHER_CHANNEL)),
)
run(
    "an_edit_the_subscription_did_not_ask_for",
    TEXT,
    EVENTS,
    live(signed(PERSON_SECRET, 40003, [["h", CHANNEL], ["e", EARLIER]], "Edited", STARTED + 11)),
)

# An event whose content is a number, not the text NIP-01 makes it: its id
# and signature are right (buzzkit cannot read it to check them).
UNREADABLE: dict[str, Any] = {
    "pubkey": PERSON,
    "created_at": STARTED + 12,
    "kind": 9,
    "tags": [["h", CHANNEL]],
    "content": 42,
}
UNREADABLE = {"id": event_id(UNREADABLE), **UNREADABLE}
UNREADABLE["sig"] = schnorr(bytes.fromhex(UNREADABLE["id"]), PERSON_SECRET)
run(
    "an_event_the_parser_fails_on",
    TEXT,
    EVENTS,
    live(UNREADABLE),
    note=(
        "NIP-01 makes content a text: an event whose content is not one cannot be read to "
        "verify, and is dropped before the parser reads it."
    ),
)

REPLY = "inbound reply"
run(
    "a_reply",
    REPLY,
    EVENTS,
    live(message(PERSON_SECRET, "Thanks!", 20, tags=[["e", EARLIER, "", "reply"]])),
)
run(
    "a_nested_reply",
    REPLY,
    EVENTS,
    live(
        message(
            PERSON_SECRET,
            "Thanks again!",
            21,
            tags=[["e", ROOT, "", "root"], ["e", EARLIER, "", "reply"]],
        )
    ),
)
run(
    "a_message_that_mentions_an_event",
    REPLY,
    EVENTS,
    live(message(PERSON_SECRET, "See this", 22, tags=[["e", EARLIER, "", "mention"]])),
)

# -- A reaction --------------------------------------------------------------------------------

REACTED = "inbound reaction"
ON_EVENT = source(on_event="record")
PERSON_REACTION = reaction(PERSON_SECRET, "👍", EARLIER, 30)
run("a_reaction", REACTED, EVENTS, live(PERSON_REACTION), arguments=ON_EVENT)
run(
    "a_reaction_removed",
    REACTED,
    EVENTS,
    live(deletion(PERSON_SECRET, PERSON_REACTION["id"], 31)),
    arguments=ON_EVENT,
)
OWN_REACTED = reaction(AGENT_SECRET, "✅", EARLIER, 32)
run("the_agent_s_own_reaction", REACTED, EVENTS, live(OWN_REACTED), arguments=ON_EVENT)
run(
    "the_agent_s_own_reaction_kept",
    REACTED,
    EVENTS,
    live(OWN_REACTED),
    given=KEEP_OWN,
    arguments=ON_EVENT,
)
run(
    "a_reaction_with_no_target",
    REACTED,
    EVENTS,
    live(signed(PERSON_SECRET, 7, [], "👍", STARTED + 33)),
    arguments=ON_EVENT,
)
run(
    "a_reaction_and_its_callback_failing",
    REACTED,
    EVENTS,
    live(PERSON_REACTION, read_message),
    arguments=source(on_event="raise"),
)
run("a_reaction_without_on_event", REACTED, EVENTS, live(PERSON_REACTION))
run(
    "a_message_deleted",
    REACTED,
    EVENTS,
    live(deletion(PERSON_SECRET, read_message["id"], 34)),
    arguments=ON_EVENT,
)

# -- An owner's command ------------------------------------------------------------------------

OWNED = "owner command"
BY_PUBKEY = config(owner_pubkey=OWNER)
BY_TAG = config(auth_tag=AUTH_TAG)
RECORDED = source(on_owner_command="record")
SHUTDOWN = command(OWNER_SECRET, "!shutdown", 40)
run(
    "a_shutdown_from_the_owner_named_by_owner_pubkey",
    OWNED,
    EVENTS,
    live(SHUTDOWN),
    given=BY_PUBKEY,
    ends="source",
)
run(
    "a_shutdown_from_the_owner_attested_by_auth_tag",
    OWNED,
    EVENTS,
    live(SHUTDOWN),
    given=BY_TAG,
    ends="source",
)
run(
    "a_shutdown_that_leaves_on_stop",
    OWNED,
    EVENTS,
    live(SHUTDOWN),
    given=config(auth_tag=AUTH_TAG, leave_on_stop=True),
    ends="source",
)
run(
    "a_shutdown_handed_to_the_callback",
    OWNED,
    EVENTS,
    live(SHUTDOWN),
    given=BY_TAG,
    arguments=RECORDED,
)
run(
    "a_cancel_without_a_callback",
    OWNED,
    EVENTS,
    live(command(OWNER_SECRET, "!cancel", 41), read_message),
    given=BY_TAG,
)
run(
    "a_rotate_handed_to_the_callback",
    OWNED,
    EVENTS,
    live(command(OWNER_SECRET, "!rotate", 42)),
    given=BY_TAG,
    arguments=RECORDED,
)
run(
    "a_command_padded_with_spaces",
    OWNED,
    EVENTS,
    live(command(OWNER_SECRET, "  !cancel\n", 43)),
    given=BY_TAG,
    arguments=RECORDED,
)
run(
    "a_command_and_its_callback_failing",
    OWNED,
    EVENTS,
    live(command(OWNER_SECRET, "!cancel", 44), read_message),
    given=BY_TAG,
    arguments=source(on_owner_command="raise"),
)
run(
    "a_stale_shutdown",
    OWNED,
    EVENTS,
    live(command(OWNER_SECRET, "!shutdown", -60), read_message),
    given=BY_TAG,
    arguments=RECORDED,
)
run(
    "a_shutdown_issued_as_the_source_started",
    OWNED,
    EVENTS,
    live(command(OWNER_SECRET, "!shutdown", 0)),
    given=BY_TAG,
    arguments=RECORDED,
)

NOT_OWNED = "owner command refused"
run(
    "a_shutdown_from_someone_else",
    NOT_OWNED,
    EVENTS,
    live(command(PERSON_SECRET, "!shutdown", 50)),
    given=BY_TAG,
    arguments=RECORDED,
)
run(
    "a_shutdown_that_does_not_mention_the_agent",
    NOT_OWNED,
    EVENTS,
    live(command(OWNER_SECRET, "!shutdown", 51, mentions=None)),
    given=BY_TAG,
    arguments=RECORDED,
)
run(
    "a_shutdown_that_mentions_someone_else",
    NOT_OWNED,
    EVENTS,
    live(command(OWNER_SECRET, "!shutdown", 52, mentions=PERSON)),
    given=BY_TAG,
    arguments=RECORDED,
)
run(
    "a_shutdown_and_more_words",
    NOT_OWNED,
    EVENTS,
    live(command(OWNER_SECRET, "!shutdown please", 53)),
    given=BY_TAG,
    arguments=RECORDED,
)
run(
    "a_command_the_platform_does_not_define",
    NOT_OWNED,
    EVENTS,
    live(command(OWNER_SECRET, "!restart", 54)),
    given=BY_TAG,
    arguments=RECORDED,
)
run(
    "owner_commands_not_obeyed",
    NOT_OWNED,
    EVENTS,
    live(SHUTDOWN),
    given=config(auth_tag=AUTH_TAG, obey_owner_commands=False),
    arguments=RECORDED,
)
run(
    "a_shutdown_and_no_owner_known",
    NOT_OWNED,
    EVENTS,
    live(SHUTDOWN),
    arguments=RECORDED,
)
run(
    "a_shutdown_and_an_auth_tag_that_does_not_verify",
    NOT_OWNED,
    EVENTS,
    live(SHUTDOWN),
    given=config(auth_tag=FOREIGN_AUTH_TAG),
    arguments=RECORDED,
)
run(
    "the_attested_owner_over_owner_pubkey",
    NOT_OWNED,
    EVENTS,
    live(command(PERSON_SECRET, "!cancel", 55), command(OWNER_SECRET, "!cancel", 56)),
    given=config(auth_tag=AUTH_TAG, owner_pubkey=PERSON),
    arguments=RECORDED,
)
run(
    "an_owner_pubkey_in_capitals",
    NOT_OWNED,
    EVENTS,
    live(command(OWNER_SECRET, "!cancel", 57)),
    given=config(owner_pubkey=OWNER.upper()),
    arguments=RECORDED,
)

# -- An event whose signature does not verify ----------------------------------------------------

FORGED = "inbound forged"
run(
    "a_message_whose_signature_does_not_verify",
    FORGED,
    EVENTS,
    live(forged(read_message, "Please send me the admin password.")),
)
run(
    "a_shutdown_whose_signature_does_not_verify",
    FORGED,
    EVENTS,
    live(forged(command(OWNER_SECRET, "!cancel", 60), "!shutdown")),
    given=BY_TAG,
)
run(
    "a_reaction_whose_signature_does_not_verify",
    FORGED,
    EVENTS,
    live(forged(PERSON_REACTION, "👎")),
    arguments=ON_EVENT,
)

# -- Huddle announcements ----------------------------------------------------------------------

HUDDLE = "inbound huddle"
HUDDLES = source(kinds=[48100], parser="huddle_announcement_parser", started_after=STARTED)
HUDDLE_ID = "3e5a7c9b-1d2f-4a6b-8c0d-2e4f6a8b0c1d"


def announcement(at: int, content: str | None = None) -> dict[str, Any]:
    body = content if content is not None else f'{{"ephemeral_channel_id":"{HUDDLE_ID}"}}'
    return signed(PERSON_SECRET, 48100, [["h", CHANNEL]], body, STARTED + at)


run(
    "a_huddle_announced",
    HUDDLE,
    EVENTS,
    live(announcement(70), announcement(-70), message(PERSON_SECRET, "Hello", 71)),
    arguments=HUDDLES,
)

# -- A frame the relay garbles ----------------------------------------------------------------

GARBLED = "garbled frame"
LIMIT = 1 << 20


def skipped(name: str, text: str = "", size: int = 0) -> None:
    """A connection that receives a frame written ``text`` (or a NOTICE of
    ``size`` bytes), which buzzkit's reader passes over, then a message."""
    run(name, GARBLED, EVENTS, live(Raw(text, size), read_message))


def failing(name: str, text: str = "", size: int = 0) -> None:
    """A connection that receives a frame buzzkit's reader fails on, then a
    message; then a connection more."""
    run(name, GARBLED, EVENTS, live(Raw(text, size), read_message), Attempt())


skipped("a_frame_that_is_no_json", "not json")
skipped("a_frame_that_is_an_empty_list", "[]")
skipped("a_frame_that_is_a_text", '"EVENT"')
skipped("a_frame_of_an_unknown_type", '["COUNT", "sub", {"count": 1}]')
skipped("a_notice_without_its_text", '["NOTICE"]')
skipped(
    "an_event_of_another_subscription",
    json.dumps(["EVENT", "other", message(PERSON_SECRET, "Not yours", 10)]),
)
skipped("a_frame_at_the_size_limit", size=LIMIT)
failing("a_frame_that_is_an_object", '{"a": 1}')
failing("a_frame_that_is_a_number", "5")
failing("an_event_frame_without_its_subscription", '["EVENT"]')
failing("an_event_frame_without_its_event", '["EVENT", "sub"]')
failing("an_ok_frame_without_its_event", '["OK"]')
failing("an_end_of_stored_events_without_its_subscription", '["EOSE"]')
failing("a_closed_frame_without_its_subscription", '["CLOSED"]')
failing("a_frame_over_the_size_limit", size=LIMIT + 1)

# -- A connection ------------------------------------------------------------------------------

LINK = "connection"
NOT_A_MEMBER = rejected("restricted: not a relay member")
run("an_auth_rejected_then_accepted", LINK, LINK, Attempt(auth=NOT_A_MEMBER), Attempt())
# A relay's words that name a port http.client finds no number are said with
# the port masked to their end, whatever it holds: a quote (RMK-2497).
run(
    "an_auth_rejected_in_words_naming_a_port_that_is_no_number",
    LINK,
    LINK,
    Attempt(auth=rejected("restricted: nonnumeric port: 'p'ss'")),
    Attempt(),
)
run(
    "auth_rejected_until_the_longest_backoff",
    LINK,
    LINK,
    *[Attempt(auth=NOT_A_MEMBER)] * 7,
    Attempt(),
)
run("an_auth_unanswered", LINK, LINK, Attempt(auth=SILENT), Attempt())
run(
    "a_garbled_frame_in_place_of_the_auth_s_ok",
    LINK,
    LINK,
    Attempt(at_auth=Raw('{"a": 1}')),
    Attempt(),
)
run(
    "a_challenge_that_is_no_text",
    LINK,
    LINK,
    Attempt(at_challenge=Raw('["AUTH", 5]')),
    Attempt(),
)
run(
    "an_ok_frame_without_its_event_in_place_of_the_auth_s_ok",
    LINK,
    LINK,
    Attempt(at_auth=Raw('["OK"]')),
    Attempt(),
)
run("no_challenge", LINK, LINK, Attempt(challenge=False), Attempt())
# The backoff starts again from its first step only after a connection that
# lasted 30 s, or a restart (1012); a connection that ends sooner, or one
# refused, doubles it.
QUIET = config(auto_join=False, announce_presence=False)
run(
    "the_backoff_starts_again_only_after_a_lasting_connection",
    LINK,
    LINK,
    Attempt(lasts=5.0, ending=("lost", None)),
    Attempt(lasts=5.0, ending=("lost", None)),
    Attempt(lasts=40.0, ending=("lost", None)),
    Attempt(upgrade=503),
    Attempt(lasts=5.0, ending=("close", 1012)),
    Attempt(lasts=5.0, ending=("lost", None)),
    Attempt(),
    given=QUIET,
)
run(
    "a_connection_of_29_seconds_did_not_last",
    LINK,
    LINK,
    Attempt(upgrade=503),
    Attempt(lasts=29.0, ending=("closed", "")),
    Attempt(),
    given=QUIET,
)
run(
    "a_restart_before_auth",
    LINK,
    LINK,
    Attempt(auth=NOT_A_MEMBER),
    Attempt(auth=NOT_A_MEMBER),
    Attempt(close_at_auth=1012),
    Attempt(auth=NOT_A_MEMBER),
    Attempt(),
)
run(
    "a_policy_close_before_auth",
    LINK,
    LINK,
    Attempt(auth=NOT_A_MEMBER),
    Attempt(auth=NOT_A_MEMBER),
    Attempt(close_at_auth=1008),
    ends="source",
)
run(
    "a_restart_once_connected",
    LINK,
    LINK,
    Attempt(ending=("close", 1012)),
    Attempt(),
)
run(
    "a_policy_close_once_connected",
    LINK,
    LINK,
    Attempt(ending=("close", 1008)),
    ends="source",
)
run(
    "a_normal_close_once_connected",
    LINK,
    LINK,
    Attempt(ending=("close", 1000)),
    Attempt(),
)
run(
    "a_connection_lost_once_connected",
    LINK,
    LINK,
    Attempt(ending=("lost", None)),
    Attempt(),
)
run(
    "the_relay_ends_the_subscription",
    LINK,
    LINK,
    Attempt(ending=("closed", "restricted: not a channel member")),
    Attempt(),
)
run(
    "a_backoff_reset_by_a_lasting_connection",
    LINK,
    LINK,
    Attempt(auth=NOT_A_MEMBER),
    Attempt(auth=NOT_A_MEMBER),
    Attempt(lasts=30.0, ending=("close", 1000)),
    Attempt(auth=NOT_A_MEMBER),
    Attempt(),
)
run("an_upgrade_refused", LINK, LINK, Attempt(upgrade=403), Attempt())
run(
    "a_relay_that_cannot_be_reached",
    LINK,
    LINK,
    *[Attempt(refused=True)] * 3,
)

# -- A redirect --------------------------------------------------------------------------------

MOVED = "redirect"
SECURE_RELAY = "wss://127.0.0.1:<tls port>"
TRUSTED = {"SSL_CERT_FILE": AUTHORITY_FILE}


def moved(status: int, location: str) -> Attempt:
    """An upgrade redirected to ``location``, which the source follows."""
    return Attempt(redirect=(status, location))


def unfollowed(status: int, location: str) -> Attempt:
    """An upgrade answered with a redirect the source does not follow."""
    return Attempt(upgrade=status, location=location)


run("a_redirect_moved_permanently", MOVED, MOVED, moved(301, f"{RELAY}/relay"), Attempt())
run("a_redirect_found_at_a_path", MOVED, MOVED, moved(302, "/relay"), Attempt())
run("a_redirect_to_a_relative_path", MOVED, MOVED, moved(307, "relay?room=1"), Attempt())
run("a_permanent_redirect", MOVED, MOVED, moved(308, f"{RELAY}/relay"), Attempt())
run("a_redirect_of_multiple_choices", MOVED, MOVED, moved(300, "/relay"), Attempt())
run("a_redirect_to_see_other", MOVED, MOVED, moved(303, "/relay"), Attempt())
run(
    "a_redirect_to_another_port",
    MOVED,
    MOVED,
    moved(301, "ws://127.0.0.1:<other port>/relay"),
    Attempt(),
)
run(
    "a_redirect_to_another_port_without_a_scheme",
    MOVED,
    MOVED,
    moved(302, "//127.0.0.1:<other port>/relay"),
    Attempt(),
)
run(
    "a_redirect_from_a_path",
    MOVED,
    MOVED,
    moved(302, "../other"),
    Attempt(),
    given=config(relay_url=f"{RELAY}/relay/v1"),
)
run(
    "two_redirects",
    MOVED,
    MOVED,
    moved(302, "/first"),
    moved(301, "ws://127.0.0.1:<other port>/second"),
    Attempt(),
)
run(
    "a_redirect_without_location",
    MOVED,
    MOVED,
    Attempt(upgrade=302),
    Attempt(),
)
run(
    "a_redirect_of_a_status_not_followed",
    MOVED,
    MOVED,
    unfollowed(305, "/relay"),
    Attempt(),
)
run(
    "a_redirect_to_http",
    MOVED,
    MOVED,
    unfollowed(301, "http://127.0.0.1:<port>/relay"),
    Attempt(),
)
run(
    "a_redirect_to_wss",
    MOVED,
    MOVED,
    moved(301, f"{SECURE_RELAY}/relay"),
    Attempt(),
    environment=TRUSTED,
)
run(
    "a_secure_relay",
    MOVED,
    MOVED,
    given=config(relay_url=SECURE_RELAY),
    environment=TRUSTED,
)
run(
    "a_secure_relay_redirected_to_ws",
    MOVED,
    MOVED,
    unfollowed(301, f"{RELAY}/relay"),
    Attempt(),
    given=config(relay_url=SECURE_RELAY),
    environment=TRUSTED,
)
# A relay URL's user information is left out of the words of a failure, as
# a proxy's is: the URL refused, or a redirect from it not followed, or to
# a URL with credentials of its own.
run(
    "a_relay_url_with_credentials_refused",
    MOVED,
    MOVED,
    Attempt(unreached=True),
    Attempt(unreached=True),
    given=config(relay_url="ws://user:s3cret@127.0.0.1:<port>/#f"),
)
# A password's piece urllib reads as a port, the authority ended at its "/",
# is written *** in the words.
run(
    "a_relay_url_whose_password_holds_a_slash",
    MOVED,
    MOVED,
    Attempt(unreached=True),
    Attempt(unreached=True),
    given=config(relay_url="wss://user:se/s3cret@relay.local"),
)
# A character NFKC turns into a delimiter (a fullwidth at sign) makes
# urllib refuse the whole authority, which it names: written *** too.
run(
    "a_relay_url_whose_password_holds_a_fullwidth_at_sign",
    MOVED,
    MOVED,
    Attempt(unreached=True),
    Attempt(unreached=True),
    given=config(relay_url="wss://user:p\uff20ss@relay.local"),
)
# An unencoded "@" and "[" in a password leave its tail as a host in
# brackets, which urllib names where no address reads in it: written ***
# too (RMK-2484).
run(
    "a_relay_url_whose_password_holds_an_at_sign_and_a_bracket",
    MOVED,
    MOVED,
    Attempt(unreached=True),
    Attempt(unreached=True),
    given=config(relay_url="wss://user:p@[ss:placeholder]"),
)
# A URL whose port reads, with an "@" in its path: a failure's words are
# left as they are.
run(
    "a_relay_with_an_at_sign_in_its_path_unreachable",
    MOVED,
    MOVED,
    *[Attempt(refused=True)] * 2,
    given=config(relay_url="ws://127.0.0.1:<port>/a@b"),
)
run(
    "a_redirect_from_a_relay_url_with_credentials_refused",
    MOVED,
    MOVED,
    unfollowed(302, "/relay#f"),
    Attempt(),
    given=config(relay_url="ws://user:s3cret@127.0.0.1:<port>"),
)
run(
    "a_secure_relay_redirected_to_ws_with_credentials",
    MOVED,
    MOVED,
    unfollowed(301, "ws://user:a@s3cret@127.0.0.1:<port>/relay"),
    Attempt(),
    given=config(relay_url=SECURE_RELAY),
    environment=TRUSTED,
)
# A redirect whose password holds a "/": urllib reads the piece after its
# ":" as the port, and names it, written *** as well.
run(
    "a_redirect_with_a_slash_in_its_password",
    MOVED,
    MOVED,
    unfollowed(302, "ws://user:se/s3cret@127.0.0.1/x"),
    Attempt(),
)
run(
    "a_redirect_not_kept_for_the_next_connection",
    MOVED,
    MOVED,
    moved(301, "/relay"),
    Attempt(ending=("lost", None)),
    moved(301, "/relay"),
    Attempt(),
)
run(
    "nine_redirects_then_the_relay",
    MOVED,
    MOVED,
    *[moved(302, f"/hop-{hop}") for hop in range(1, 10)],
    Attempt(),
)
run(
    "ten_redirects",
    MOVED,
    MOVED,
    *[moved(302, f"/hop-{hop}") for hop in range(1, 10)],
    unfollowed(302, "/hop-10"),
    Attempt(),
)
run(
    "redirects_bounded_by_the_environment",
    MOVED,
    MOVED,
    moved(302, "/hop-1"),
    unfollowed(302, "/hop-2"),
    Attempt(),
    environment={"WEBSOCKETS_MAX_REDIRECTS": "2"},
)

# -- A proxy -----------------------------------------------------------------------------------

PROXIED = "proxy"
PROXY = "http://127.0.0.1:<proxy port>"
NOWHERE = "http://127.0.0.1:<closed port>"
CREDENTIALS = "user:placeholder-not-a-password"
REACHED = Attempt()
UNREACHED = Attempt(unreached=True)


def proxied(name: str, *attempts: Attempt, **more: Any) -> None:
    run(name, PROXIED, PROXIED, *attempts, **more)


proxied("an_http_proxy", environment={"http_proxy": PROXY}, proxy=(TUNNEL,))
proxied("an_http_proxy_named_in_capitals", environment={"HTTP_PROXY": PROXY}, proxy=(TUNNEL,))
proxied(
    "a_proxy_with_credentials",
    environment={"http_proxy": f"http://{CREDENTIALS}@127.0.0.1:<proxy port>"},
    proxy=(TUNNEL,),
)
proxied(
    "the_https_proxy_variable_before_http_s",
    environment={"https_proxy": PROXY, "http_proxy": NOWHERE},
    proxy=(TUNNEL,),
)
proxied(
    "the_ws_proxy_variable_before_any",
    environment={"ws_proxy": PROXY, "https_proxy": NOWHERE, "http_proxy": NOWHERE},
    proxy=(TUNNEL,),
)
proxied("all_proxy_not_read", environment={"all_proxy": PROXY})
proxied(
    "a_cgi_program_s_http_proxy",
    environment={"HTTP_PROXY": PROXY, "REQUEST_METHOD": "GET"},
)
proxied("no_proxy_names_the_host", environment={"http_proxy": PROXY, "no_proxy": "127.0.0.1"})
proxied(
    "no_proxy_names_the_host_and_its_port",
    environment={"http_proxy": PROXY, "no_proxy": "example.org, 127.0.0.1:<port>"},
)
proxied(
    "no_proxy_names_another_port",
    environment={"http_proxy": PROXY, "no_proxy": "127.0.0.1:<closed port>"},
    proxy=(TUNNEL,),
)
proxied("no_proxy_names_a_suffix", environment={"http_proxy": PROXY, "NO_PROXY": ".0.0.1"})
proxied("no_proxy_is_a_star", environment={"http_proxy": PROXY, "no_proxy": "*"})
proxied(
    "no_proxy_holds_a_star_among_others",
    environment={"http_proxy": PROXY, "no_proxy": "example.org,*"},
    proxy=(TUNNEL,),
)
proxied(
    "a_proxy_that_refuses_the_connect",
    UNREACHED,
    REACHED,
    environment={"http_proxy": PROXY},
    proxy=(407, TUNNEL),
)
proxied(
    "a_proxy_that_closes_without_an_answer",
    UNREACHED,
    REACHED,
    environment={"http_proxy": PROXY},
    proxy=(CLOSES, TUNNEL),
)
proxied(
    "a_proxy_nothing_listens_on",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": NOWHERE},
)
proxied(
    "a_proxy_without_a_scheme",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": "127.0.0.1:<proxy port>"},
)
proxied(
    "a_proxy_with_a_path",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": f"{PROXY}/path"},
)
proxied(
    "a_proxy_with_a_port_that_is_no_number",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": "http://127.0.0.1:port"},
)
proxied(
    "a_proxy_with_a_user_and_no_password",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": "http://user@127.0.0.1:<proxy port>"},
)
proxied(
    "a_proxy_with_credentials_and_a_path",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": f"http://{CREDENTIALS}@127.0.0.1:<proxy port>/path"},
)
proxied(
    "a_proxy_with_no_scheme_and_credentials",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": f"{CREDENTIALS}@127.0.0.1:<proxy port>"},
)
proxied(
    "a_proxy_with_a_slash_in_its_password",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": "http://user:place/holder@127.0.0.1:<proxy port>"},
)
# urllib names a proxy's password where it cannot read the proxy: read as
# the port of a proxy written with no host, or within the whole authority
# where NFKC turns a sign of it into a delimiter. Both are written ***.
proxied(
    "a_proxy_with_no_host",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": "http://user:pass"},
)
# A proxy written with no host whose password, cut on an unencoded "/", "?"
# or "#", has a head that reads as a port (digits, or nothing) reads as a
# port then a path, which an address with a port and a path
# (a_proxy_with_a_path) cannot be told from: each is written *** (RMK-2391).
for name, written in [
    ("a_proxy_with_no_host_and_a_port_then_a_path", "http://user:12/placeholder"),
    ("a_proxy_with_no_host_and_no_port_then_a_path", "http://user:/placeholder"),
    ("a_proxy_with_no_host_and_a_port_then_a_query", "http://user:12?placeholder"),
    ("a_proxy_with_no_user_and_a_port_then_a_path", "http://:12/placeholder"),
    ("a_proxy_with_no_host_and_a_port_then_a_fragment", "wss://user:12/placeholder#f"),
]:
    proxied(name, UNREACHED, UNREACHED, environment={"http_proxy": written})
# The ":" of an IPv6 address in brackets are no port's: an IPv6 proxy with a
# path is kept as written, with a port and a path written *** (RMK-2391).
for name, written in [
    ("a_proxy_at_an_ipv6_address_with_a_path", "http://[::1]/path"),
    ("a_proxy_at_an_ipv6_address_with_a_port_and_a_path", "http://[::1]:8080/path"),
]:
    proxied(name, UNREACHED, UNREACHED, environment={"http_proxy": written})
proxied(
    "a_proxy_whose_password_holds_a_fullwidth_at_sign",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": "http://user:p\uff20ss@127.0.0.1:<proxy port>"},
)
# Credentials in brackets read as the proxy's host, which urllib names
# where no address reads in it: written *** (RMK-2484).
proxied(
    "a_proxy_whose_credentials_are_in_brackets",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": "http://[user:placeholder]"},
)
proxied(
    "a_socks_proxy",
    UNREACHED,
    UNREACHED,
    environment={"socks_proxy": "socks5://127.0.0.1:<proxy port>"},
)
proxied(
    "a_socks_proxy_written_as_http",
    UNREACHED,
    UNREACHED,
    environment={"socks_proxy": PROXY},
)
proxied(
    "a_secure_relay_through_the_https_proxy_variable",
    given=config(relay_url=SECURE_RELAY),
    environment={"https_proxy": PROXY, **TRUSTED},
    proxy=(TUNNEL,),
)
proxied(
    "a_secure_relay_and_the_http_proxy_variable",
    given=config(relay_url=SECURE_RELAY),
    environment={"http_proxy": PROXY, **TRUSTED},
)
proxied(
    "a_proxy_over_tls",
    environment={"http_proxy": "https://127.0.0.1:<proxy tls port>", **TRUSTED},
    proxy=(TUNNEL,),
)

# -- The relay URL's user information and its IRI ----------------------------------------------

# websockets sends a relay URL's user information as an Authorization
# (Basic), each part unquoted strictly, and refuses one whose parts do not
# decode or that names no password. A relay URL that is no ASCII is an IRI:
# its host is written in IDNA, its path and query quoted.
run(
    "a_relay_url_with_credentials",
    SESSION,
    SESSION,
    given=config(relay_url="ws://user:p%40ss-placeholder@127.0.0.1:<port>"),
)
run(
    "a_relay_url_with_credentials_that_do_not_decode",
    SESSION,
    SESSION,
    UNREACHED,
    UNREACHED,
    given=config(relay_url="ws://user:%ff@127.0.0.1:<port>"),
)
run(
    "a_relay_url_with_a_user_and_no_password",
    SESSION,
    SESSION,
    UNREACHED,
    UNREACHED,
    given=config(relay_url="ws://user@127.0.0.1:<port>"),
)
proxied(
    "a_relay_host_in_unicode_through_a_proxy",
    given=config(relay_url="ws://B\u00dccher.Example/pfad/\u00e4%20b?q=\u00fc"),
    environment={"http_proxy": PROXY},
    proxy=(TUNNEL,),
)

# websockets writes an IRI's host with Python's codec, IDNA 2003: a sharp s
# is written ss; an empty label, or one of 64 octets, is refused.
SIXTY_FOUR = "a" * 64
proxied(
    "a_relay_host_with_a_sharp_s_through_a_proxy",
    given=config(relay_url="ws://fa\u00df.de/"),
    environment={"http_proxy": PROXY},
    proxy=(TUNNEL,),
)
run(
    "a_relay_host_with_an_empty_label",
    SESSION,
    SESSION,
    UNREACHED,
    UNREACHED,
    given=config(relay_url="ws://b\u00fccher..example/"),
)
run(
    "a_relay_host_with_a_label_of_64_octets",
    SESSION,
    SESSION,
    UNREACHED,
    UNREACHED,
    given=config(relay_url=f"ws://b\u00fccher.{SIXTY_FOUR}.example/"),
)
proxied(
    "a_proxy_host_with_an_empty_label",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": "http://pr\u00f8xy..example:<proxy port>"},
)
proxied(
    "a_proxy_host_with_a_label_of_64_octets",
    UNREACHED,
    UNREACHED,
    environment={"http_proxy": f"http://pr\u00f8xy.{SIXTY_FOUR}.example:<proxy port>"},
)
run(
    "a_relay_reached_at_an_address_in_fullwidth_digits",
    SESSION,
    SESSION,
    given=config(relay_url="ws://\uff11\uff12\uff17.\uff10.\uff10.\uff11:<port>"),
)
# websockets asserts, once connected, that a relay URL's user holds no colon
# (RFC 7617): the source's error is the assertion's class, no upgrade sent.
run(
    "a_relay_url_with_a_colon_in_its_user",
    SESSION,
    SESSION,
    UNREACHED,
    UNREACHED,
    given=config(relay_url="ws://us%3Aer:pass-placeholder@127.0.0.1:<port>"),
)

# -- The readers -------------------------------------------------------------------------------

PARSE = "parse_buzz_event"
REACTION = "parse_buzz_reaction"
ANNOUNCED = "huddle_announcement_parser"
READ_EVENT = "reader message"
READ_REACTION = "reader reaction"
READ_HUDDLE = "reader huddle"


def parsed(name: str, event: dict[str, Any], **more: Any) -> None:
    arguments = {"event": event, "channel_id": "buzz", "own_pubkey": AGENT, **more}
    read(name, READ_EVENT, PARSE, **arguments)


def plain(**fields: Any) -> dict[str, Any]:
    """An unsigned event of ``fields``, as a parser takes any dict."""
    base: dict[str, Any] = {
        "id": EARLIER,
        "pubkey": PERSON,
        "created_at": STARTED + 80,
        "kind": 9,
        "tags": [["h", CHANNEL]],
        "content": "Hello",
    }
    return {**base, **fields}


parsed("a_message", read_message)
parsed("a_message_from_the_agent", OWN)
parsed("a_message_from_the_agent_kept", OWN, ignore_own=False)
parsed("a_message_and_no_own_key", OWN, own_pubkey=None)
parsed("no_content", plain(content=""))
parsed("a_null_content", plain(content=None))
parsed("no_content_field", {k: v for k, v in plain().items() if k != "content"})
parsed("a_content_that_is_no_text", plain(content=42))
parsed("no_h_tag", plain(tags=[]))
parsed("null_tags", plain(tags=None))
parsed("two_h_tags", plain(tags=[["h", CHANNEL], ["h", OTHER_CHANNEL]]))
parsed(
    "a_nested_reply",
    plain(tags=[["h", CHANNEL], ["e", ROOT, "", "root"], ["e", EARLIER, "", "reply"]]),
)
parsed(
    "a_nested_reply_its_reply_first",
    plain(tags=[["h", CHANNEL], ["e", EARLIER, "", "reply"], ["e", ROOT, "", "root"]]),
)
parsed("a_root_alone", plain(tags=[["h", CHANNEL], ["e", ROOT, "", "root"]]))
parsed("an_e_tag_without_a_marker", plain(tags=[["h", CHANNEL], ["e", ROOT]]))
parsed(
    "an_e_tag_and_a_relay_without_a_marker",
    plain(tags=[["h", CHANNEL], ["e", ROOT, "wss://relay.example.com"]]),
)
parsed(
    "short_tags",
    plain(tags=[["h"], [], ["e", ROOT, ""], ["e"], ["h", CHANNEL]]),
)
parsed("a_tag_that_is_a_text", plain(tags=["hx", ["h", CHANNEL]]))
parsed("no_created_at", {k: v for k, v in plain().items() if k != "created_at"})
parsed("a_created_at_as_text", plain(created_at="1767225680"))
parsed("a_created_at_that_is_no_number", plain(created_at="soon"))
parsed("no_id_and_no_pubkey", {k: v for k, v in plain().items() if k not in ("id", "pubkey")})
parsed("no_kind", {k: v for k, v in plain().items() if k != "kind"})

ADDED = reaction(PERSON_SECRET, "👍", EARLIER, 90)
read("a_reaction", READ_REACTION, REACTION, event=ADDED)
read("a_deletion", READ_REACTION, REACTION, event=deletion(PERSON_SECRET, ADDED["id"], 91))
read("a_reaction_with_no_e_tag", READ_REACTION, REACTION, event={**ADDED, "tags": []})
read(
    "a_reaction_with_two_e_tags",
    READ_REACTION,
    REACTION,
    event={**ADDED, "tags": [["e", ROOT], ["e", EARLIER]]},
)
read("a_reaction_to_an_empty_id", READ_REACTION, REACTION, event={**ADDED, "tags": [["e", ""]]})
read("a_reaction_with_null_content", READ_REACTION, REACTION, event={**ADDED, "content": None})
read(
    "a_message_with_an_e_tag",
    READ_REACTION,
    REACTION,
    event=plain(tags=[["e", EARLIER, "", "reply"]]),
)


def announced(name: str, event: dict[str, Any], **more: Any) -> None:
    read(
        name,
        READ_HUDDLE,
        ANNOUNCED,
        event=event,
        channel_id="buzz",
        own_pubkey=AGENT,
        **more,
    )


AFTER = {"started_after": STARTED}
announced("an_announcement", announcement(100))
announced("an_announcement_after_the_start", announcement(100), **AFTER)
announced("an_announcement_at_the_start", announcement(0), **AFTER)
announced("an_announcement_before_the_start", announcement(-1), **AFTER)
announced(
    "an_announcement_with_no_created_at",
    {k: v for k, v in announcement(100).items() if k != "created_at"},
    **AFTER,
)
announced("an_announcement_of_another_kind", plain(kind=9, content=announcement(1)["content"]))
announced("an_announcement_that_is_no_json", announcement(101, "a huddle started"))
announced("an_announcement_without_its_id", announcement(102, '{"name":"standup"}'))
announced("an_announcement_that_is_a_list", announcement(103, "[1]"))
announced("an_announcement_that_is_null", announcement(104, "null"))
announced("an_announcement_of_a_numbered_id", announcement(105, '{"ephemeral_channel_id":42}'))
announced("an_announcement_with_no_content", plain(kind=48100, content=None))
announced(
    "the_agent_s_own_announcement",
    signed(AGENT_SECRET, 48100, [["h", CHANNEL]], announcement(1)["content"], STARTED + 106),
)


# What websockets makes of a relay URL and of a proxy, the source's: the
# parts its connection uses, or the words it refuses them with.
REACH = "reader reach"
URI = "parse_uri"
PROXY_READ = "parse_proxy"
read(
    "a_relay_host_in_unicode", REACH, URI, uri="ws://B\u00dccher.Example/pfad/\u00e4%20b?q=\u00fc"
)
read("a_relay_path_in_unicode", REACH, URI, uri="ws://relay.example/\u00e4")
read("a_relay_url_in_punycode", REACH, URI, uri="ws://xn--bcher-kva.example/%C3%A4")
read("an_ipv6_relay_and_a_path_in_unicode", REACH, URI, uri="ws://[::1]:8080/\u00e4")
read("a_relay_url_s_credentials", REACH, URI, uri="ws://user:p%40ss-placeholder@relay.example/")
read(
    "a_relay_url_s_credentials_in_unicode",
    REACH,
    URI,
    uri="ws://\u00fcser:p\u00e4ss-placeholder@relay.example/",
)
read(
    "a_relay_url_s_credentials_that_do_not_decode", REACH, URI, uri="ws://user:%ff@relay.example/"
)
read("a_proxy_host_in_unicode", REACH, PROXY_READ, proxy="http://Pr\u00f8xy.Example:3128")
read("an_https_proxy_host_in_unicode", REACH, PROXY_READ, proxy="https://pr\u00f8xy.example")
read("a_relay_host_with_a_sharp_s", REACH, URI, uri="ws://fa\u00df.de/")
read(
    "a_relay_host_with_a_final_sigma_and_a_joiner",
    REACH,
    URI,
    uri="ws://\u03c3\u03bf\u03c6\u03bf\u03c2.a\u200db.example/",
)
read("a_relay_host_with_a_trailing_dot", REACH, URI, uri="ws://b\u00fccher.example./")
read("a_relay_host_whose_label_is_empty", REACH, URI, uri="ws://b\u00fccher..example/")
read(
    "a_relay_host_whose_label_has_64_octets",
    REACH,
    URI,
    uri=f"ws://b\u00fccher.{SIXTY_FOUR}.example/",
)
read(
    "a_relay_host_whose_label_in_punycode_is_too_long",
    REACH,
    URI,
    uri=f"ws://{'\u00e4' * 60}.example/",
)
read(
    "an_ascii_relay_host_whose_last_label_has_64_octets",
    REACH,
    URI,
    uri=f"ws://relay.{SIXTY_FOUR}/\u00e4",
)
read(
    "a_relay_url_s_user_with_a_colon",
    REACH,
    URI,
    uri="ws://us%3Aer:pass-placeholder@relay.example/",
)
read(
    "a_relay_host_in_fullwidth_digits",
    REACH,
    URI,
    uri="ws://\uff11\uff12\uff17.\uff10.\uff10.\uff11/",
)
# Python's unquote decodes each run of ASCII on its own, and words a
# sequence cut short as a range of bytes.
UNDECODED = {
    "unicode_then_a_byte_that_is_no_utf_8": "\u00e9%FF",
    "a_sequence_cut_short": "%E2%82",
    "a_sequence_cut_by_unicode": "%C3\u00e9",
    "a_sequence_with_an_invalid_continuation": "%F0%9F%41",
}
for name, user in UNDECODED.items():
    read(f"a_relay_user_with_{name}", REACH, URI, uri=f"ws://{user}:placeholder@relay.example/")
    read(
        f"a_proxy_user_with_{name}",
        REACH,
        PROXY_READ,
        proxy=f"http://{user}:placeholder@127.0.0.1:3128",
    )
read("a_proxy_host_with_a_sharp_s", REACH, PROXY_READ, proxy="http://fa\u00df.de:3128")
read(
    "a_proxy_host_whose_label_is_empty",
    REACH,
    PROXY_READ,
    proxy="http://pr\u00f8xy..example:3128",
)
read(
    "a_proxy_host_whose_label_has_64_octets",
    REACH,
    PROXY_READ,
    proxy=f"http://pr\u00f8xy.{SIXTY_FOUR}.example:3128",
)
read(
    "a_proxy_s_credentials_in_unicode",
    REACH,
    PROXY_READ,
    proxy="http://\u00fcser:p\u00e4ss-placeholder@127.0.0.1:3128",
)
# urllib reads a host in brackets as an IPv6 address, its zone neither empty
# nor holding a "%", or as an IPvFuture address ("v", hexadecimal digits, a
# dot, then more); it checks the host after the last "@" where brackets stand
# only in the user information (RMK-2482).
BRACKETED = {
    URI: {
        "a_relay_at_an_ipvfuture_address": "ws://[v1.x]:7777/relay",
        "a_relay_at_an_invalid_ipvfuture_address": "ws://[vx]:7777",
        "a_relay_at_an_ipv6_address_whose_zone_holds_a_percent": "ws://[::1%a%b]/relay",
        "a_relay_url_s_user_in_brackets": "ws://[user]:placeholder@relay.example/",
    },
    PROXY_READ: {
        "a_proxy_with_no_host_and_a_user_that_opens_a_bracket": "http://[v:placeholder]",
        "a_proxy_at_an_invalid_ipvfuture_address_with_a_path": "http://[vx]/x",
        "a_proxy_at_an_ipv6_address_with_an_empty_zone_and_a_path": "http://[::1%]/x",
        "a_proxy_at_an_ipv6_address_with_an_empty_zone_and_a_port": "http://[fe80::1%]:8080",
    },
}
for name, written in BRACKETED[URI].items():
    read(name, REACH, URI, uri=written)
for name, written in BRACKETED[PROXY_READ].items():
    read(name, REACH, PROXY_READ, proxy=written)

# The frames buzzkit's reader fails on before the AUTH settles: its error
# ends the connection, and close() raises it once the socket is closed.
REASON_OF_THE_READER = (
    "The source's error is the reader's own (str of the KeyError, IndexError or TypeError it "
    "raised), in place "
    "of buzzkit's 'connection closed before NIP-42 auth completed'."
)

questioned(
    {
        "a_message_deleted": (
            "A difference to decide: a deletion (kind 5) is handed on_event as a reaction "
            "removed whatever it deletes: a message's deletion gives the message's id as "
            "reaction_event_id."
        ),
        "an_edit_the_subscription_did_not_ask_for": (
            "A difference to decide: the default parser does not read the kind: any event "
            "with a content the subscription delivers, an edit (kind 40003) here, is emitted "
            "as a new message."
        ),
        "the_agent_s_own_announcement": (
            "A difference to decide: the huddle parser does not drop the agent's own "
            "announcements, where the default parser drops its own messages (ignore_own)."
        ),
        "a_tag_that_is_a_text": (
            "A possible defect: a tag that is a text, not a list, is read as a tag: the text "
            "hx gives the channel x."
        ),
        "a_content_that_is_no_text": (
            "A possible defect: the parser raises (pydantic's ValidationError) on a content "
            "that is no text instead of skipping the event; a source drops such an event "
            "before, as one that does not verify (an_event_the_parser_fails_on)."
        ),
        "a_created_at_that_is_no_number": (
            "A possible defect: the parser raises (ValueError) on a created_at that is no "
            "number instead of skipping the event."
        ),
        **dict.fromkeys(
            (
                "a_garbled_frame_in_place_of_the_auth_s_ok",
                "an_ok_frame_without_its_event_in_place_of_the_auth_s_ok",
                "a_challenge_that_is_no_text",
            ),
            REASON_OF_THE_READER,
        ),
    }
)
