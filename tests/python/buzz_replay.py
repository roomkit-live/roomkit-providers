"""The replay of the Buzz provider's recorded cases through the Python
package: what the package's provider posted and gave, what its relay
source exchanged with a relay and handed on, what its readers read, and
where that differs from what RoomKit's own ``BuzzProvider`` and
``BuzzRelaySource`` did.

A send case is asked as RoomKit's ``BuzzChannel`` asks it: the provider is
the package's ``Buzz``, over a ``BuzzRelay`` built from the case's
configuration and never started (the bridge does not need the WebSocket,
which the source's cases replay), its requests sent to a local fake of the
relay's HTTP bridge, and built in the proxy variables the case names. A
case whose source has no client is a provider over a source that is gone.

A source case is a session of the package's ``BuzzRelay``, started as a
kit starts it, with a local fake of a relay (``buzz_relay``) serving the
case's attempts, its waits the native replay's script, its clock the
capture's; where the case names an environment, it is built in it, with a
fake proxy. It ends as the case says: stopped once its session settled, or
once it sent its AUTH or its join, or by itself. A reader case calls the
package's reader on the case's event.

The comparison is the Rust replay's (``harness::buzz`` and
``harness::sms::webhook`` of ``crates/roomkit-providers-client``), in its
words. An event the client signed is written ``<id>``, ``<sig>`` and
``<now>`` once it checks; NIP-98's nonce ``<nonce>`` once it is a UUID, its
payload ``<body sha256>`` once it is the body's hash.
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import copy
import errno
import gc
import hashlib
import json
import os
import socket
import ssl
from collections import Counter
from collections.abc import Iterator
from dataclasses import dataclass, field, replace
from typing import Any

from buzz_relay import Ports, RelayFake, now, signed_written
from discord_replay import event_of
from fake_endpoint import Authority, Fake, Refused, Reply, Seen, Tunnel, Whole
from replay_cases import (
    CLOCK,
    REFUSED,
    ROOT,
    SHORT_TIMEOUTS,
    _requests_differ,
    _text,
    port_of,
    refused_throughout,
    reply_of,
    set_apart,
)
from roomkit.models.delivery import InboundMessage
from roomkit.sources.buzz import huddle_announcement_parser
from roomkit_providers import _native
from roomkit_providers.buzz import _provider
from roomkit_providers.buzz.relay import (
    Buzz,
    BuzzConfig,
    BuzzRelay,
    parse_buzz_event,
    parse_buzz_reaction,
)
from sms_replay import judged

FIXTURES = ROOT / "crates/roomkit-providers-buzz/tests/fixtures"
# The relay channel every send case reads.
RELAY_CHANNEL = "6f1c2b9e-4d3a-4f5b-8c7d-0e1f2a3b4c5d"
# The bridge's timeout, in seconds, where a case sets none apart: buzzkit's.
READ_TIMEOUT = 20.0
# The longest a session may take: one that does not end is a failure.
PATIENCE = 20.0
# A connection the capture lost once the request was read.
LOST = "the connection is lost"
# What stands for a nonce, for the hash of a body, for the fake's port.
NONCE, BODY_SHA256, PORT = "<nonce>", "<body sha256>", "<port>"
# The kind of NIP-98's event.
KIND_HTTP_AUTH = 27235
# The kind of the event a source joins its channel with.
KIND_JOIN = 9000
# What stands for the user agent a client sends a proxy.
PROXY_USER_AGENT = "<user agent>"
# What stands for the file of the capture's authority.
AUTHORITY_FILE = "<authority file>"
# What a source reads of its environment, beside the names that end in
# `_proxy`, in any case.
READ = ("request_method", "ssl_cert_file", "ssl_cert_dir", "websockets_max_redirects")

# What a send case's configuration holds beside `BuzzConfig`'s arguments:
# the source's state, and the proxy variables the call is made in.
NOT_BUZZ_CONFIG = ("source", "environment")

# The send case the Rust replay names, with the start of its difference: an
# IPv6 range in NO_PROXY, which httpx 0.29 refuses (all://[fd00::/8]) and the
# HTTP client reads, so that the provider posts through the case's proxy.
NAMED_SENDS = {
    "a_proxy_and_an_ipv6_range_in_no_proxy": ["the result"],
}

# The source cases the Rust replay names (``replay/inbound.rs``), with the
# start of each difference: a relay's close of a code tungstenite does not
# accept, which it rewrites to 1002 where websockets reads 1014 and refuses
# 999 with a close of its own; a text that is no UTF-8, whose byte
# tungstenite does not keep, nor its index in a fragmented text.
CLOSE_CODE_REWRITTEN = ["connections is", "statuses is"]
UTF8_UNTOLD = ["connections is", "statuses is"]
NAMED_SESSIONS = {
    "a_join_the_relay_closes_on_with_1014": CLOSE_CODE_REWRITTEN,
    "a_join_the_relay_closes_on_with_999": CLOSE_CODE_REWRITTEN,
    "a_join_answered_in_latin_1": UTF8_UNTOLD,
    "a_join_answered_by_a_fragmented_text_of_no_utf8": UTF8_UNTOLD,
}

# What websockets offers in every upgrade, where the native source
# (tungstenite) offers no extension: the one difference every session
# shows, set apart from each connection Python made rather than named case
# by case, as the Rust replay sets it apart (``replay/inbound/offered.rs``).
# The fake agrees to no extension, so every frame of the cases is plain to
# both sources.
PYTHON_OFFERS = "permessage-deflate; client_max_window_bits"

# The calls of a source case; any other is a reader's.
SESSIONS = ("session", "connection", "relay_events", "redirect", "proxy")
# websockets' readers of a relay URL and of a proxy, which the package does
# not call: the native connection reads both, and the crate's replay holds
# these cases. The sessions on such URLs run through the package.
URL_READERS = ("parse_uri", "parse_proxy")


def fixture(kind: str = "") -> dict[str, Any]:
    """The fixture of `kind`: the sends, or ``inbound``."""
    suffix = f"_{kind}" if kind else ""
    path = FIXTURES / f"python_buzz{suffix}_cases.json"
    # The Linux capture uses 111 for a refused connection. asyncio
    # includes the host's errno in this message (61 on macOS).
    captured = path.read_text(encoding="utf-8")
    return json.loads(
        captured.replace(
            "[Errno 111] Connect call failed", f"[Errno {errno.ECONNREFUSED}] Connect call failed"
        )
    )


@contextlib.contextmanager
def environment(**variables: str) -> Iterator[None]:
    """The environment a source is built in: this process's, without what
    a source reads of it, and with `variables`. It is put back after."""
    kept = dict(os.environ)
    for name in [name for name in kept if _is_read(name)]:
        del os.environ[name]
    os.environ.update(variables)
    try:
        yield
    finally:
        os.environ.clear()
        os.environ.update(kept)


def _is_read(name: str) -> bool:
    return name.lower().endswith("_proxy") or name.lower() in READ


# -- The sends -----------------------------------------------------------------------------


@dataclass
class Replayed:
    """What replaying a send case gave."""

    key: str = ""
    result: Any = None
    error: Exception | None = None
    seen: list[Seen] = field(default_factory=list)
    waits: list[float] = field(default_factory=list)
    # As the shared request comparison reads a call.
    request_key: str | None = None


def served_as_the_rust_replay(case: dict[str, Any]) -> dict[str, Any]:
    """`case` as the fake serves it and the comparison reads it, as the Rust
    replay does: a connection lost once the request was read served as one
    refused, the request read, then the connection closed; httpx's
    User-Agent left out, the package naming its own; the authorization
    written ``Nostr <event>``, as a replay writes the one it sees."""
    case = copy.deepcopy(case)
    for exchange in case["exchanges"]:
        if exchange["response"].get("failure") == LOST:
            exchange["response"]["failure"] = REFUSED
        headers = exchange["request"]["headers"]
        headers.pop("user-agent", None)
        authorization = headers.get("authorization")
        if isinstance(authorization, dict):
            headers["authorization"] = f"{authorization['scheme']} {_text(authorization['event'])}"
    return case


def _is_uuid(text: str) -> bool:
    """Whether `text` is a UUID as Python's ``str(uuid4())`` writes it."""
    groups = text.split("-")
    hex_digits = all(char == "-" or char in "0123456789abcdef" for char in text)
    lengths = [len(group) for group in groups]
    return lengths == [8, 4, 4, 4, 12] and hex_digits and groups[2].startswith("4")


def _authorization_written(
    authorization: str, body: bytes, port: str | None, within: range
) -> str | None:
    """NIP-98's ``Nostr <base64 event>``, as the fixture writes it, where
    its event checks: signed, of NIP-98's kind, its nonce a UUID, its
    payload the hash of `body`; the fake's `port` written ``<port>`` in its
    URL."""
    if not authorization.startswith("Nostr "):
        return None
    try:
        event = json.loads(base64.b64decode(authorization.removeprefix("Nostr "), validate=True))
    except ValueError:
        return None
    if not isinstance(event, dict) or event.get("kind") != KIND_HTTP_AUTH:
        return None
    if not signed_written(event, within):
        return None
    for tag in event.get("tags", []):
        if not isinstance(tag, list) or len(tag) < 2 or not isinstance(tag[1], str):
            continue
        name, text = tag[0], tag[1]
        if name == "nonce" and _is_uuid(text):
            tag[1] = NONCE
        elif name == "payload" and text == hashlib.sha256(body).hexdigest():
            tag[1] = BODY_SHA256
        elif name == "u" and port is not None:
            tag[1] = text.replace(f":{port}/", f":{PORT}/", 1)
    return f"Nostr {_text(event)}"


def written_as_python(seen: Seen, within: range) -> Seen:
    """`seen` written as the fixture writes Python's request, where its
    signed events check: its authorization decoded, its body's id,
    signature and time. Anything that does not check is left as it was
    sent, which then differs."""
    headers, lines, body = dict(seen.headers), list(seen.lines), seen.body
    port = seen.headers.get("host", "").rpartition(":")[2] or None
    authorization = seen.headers.get("authorization")
    if authorization is not None:
        decoded = _authorization_written(authorization, seen.body, port, within)
        if decoded is not None:
            headers["authorization"] = decoded
            lines = [(name, decoded if name == "authorization" else value) for name, value in lines]
    try:
        event = json.loads(seen.body)
    except ValueError:
        event = None
    if signed_written(event, within):
        body = _text(event).encode()
    return replace(seen, headers=headers, lines=lines, body=body)


async def _called(provider: Buzz, asked: dict[str, Any]) -> Any:
    """What the provider's method the request names gave, as the capture
    writes it."""
    method = asked["method"]
    if method == "send":
        event = event_of(asked["content"], asked["thread_id"])
        result = await provider.send(event, asked["to"])
    elif method == "send_reaction":
        result = await provider.send_reaction(asked["target_event_id"], asked["emoji"])
    else:
        result = await provider.remove_reaction(asked["reaction_event_id"])
    return result.model_dump(mode="json")


def gone(relay: BuzzRelay) -> None:
    """Takes the native source away from `relay`, as the capture took the
    client away from Python's: its provider reaches a source that is
    gone."""
    relay._native = None  # type: ignore[assignment]
    gc.collect()


async def replay_send(case: dict[str, Any], fake: Fake) -> Replayed:
    """Replays the send `case`: its provider's requests sent to `fake`,
    which answers with the case's exchanges."""
    served = served_as_the_rust_replay(case)
    given = case["config"]
    config = {name: value for name, value in given.items() if name not in NOT_BUZZ_CONFIG}
    config["relay_url"] = config["relay_url"].replace(PORT, str(port_of(case, fake)))
    replayed = Replayed(key=config["private_key"])
    short = SHORT_TIMEOUTS.get(set_apart(served))
    # The provider reads the proxy variables when it is built, where
    # buzzkit's client reads them at each post.
    with environment(**given.get("environment", {})):
        relay = BuzzRelay(BuzzConfig(**config), relay_channel_id=RELAY_CHANNEL)
        relay._native, _ = _native._buzz_replaying(
            relay._native, 1, int(CLOCK), short or READ_TIMEOUT
        )
    provider = Buzz(relay)
    if case["config"].get("source") == "no client":
        gone(relay)
    fake.answer(*(reply_of(exchange["response"]) for exchange in served["exchanges"]))
    since = now()
    try:
        replayed.result = await _called(provider, case["request"])
    except Exception as error:
        replayed.error = error
    await provider.close()
    await fake.served()
    within = range(since, now() + 1)
    replayed.seen = [written_as_python(seen, within) for seen in fake.seen]
    fake.seen.clear()
    return replayed


def differences_of_a_send(case: dict[str, Any], replayed: Replayed) -> list[str]:
    """Every way `replayed` differs from what Python did of `case`."""
    found: list[str] = []
    served = served_as_the_rust_replay(case)
    refused = refused_throughout(case)
    _requests_differ(served, replayed.key, replayed, found, refused=refused)  # type: ignore[arg-type]
    expected = case["expected"]
    if replayed.error is not None:
        found.append(f"a failure where Python answers: {replayed.error!r}")
    elif _text(replayed.result) != _text(expected.get("result")):
        found.append(f"the result: {_text(replayed.result)}")
    return found


async def every_send() -> tuple[dict[str, int], list[str]]:
    """Replays every send case on one fake of the bridge: how many replay
    as Python or as the Rust replay names them, and what is wrong, case by
    case."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    async with Fake() as fake:
        for case in fixture()["cases"]:
            replayed = await replay_send(case, fake)
            judged(case["name"], differences_of_a_send(case, replayed), NAMED_SENDS, counts, wrong)
    return dict(counts), wrong


# -- The sessions --------------------------------------------------------------------------


def proxy_replies(script: Any, port: int) -> list[Reply]:
    """The replies of the fake proxy a case's script names (``tunnel``,
    ``closes``, or a status), each tunnel carried to `port`."""
    replies: list[Reply] = []
    for reply in script or []:
        if reply == "tunnel":
            replies.append(Tunnel(port))
        elif reply == "closes":
            replies.append(Refused())
        elif isinstance(reply, int):
            replies.append(Whole(reply, {}, b""))
        else:
            raise AssertionError(f"a proxy's reply the replay does not read: {reply}")
    return replies


def proxied(seen: list[Seen], ports: Ports) -> list[dict[str, Any]]:
    """The requests the fake proxy read, as the fixture writes them: the
    method, the target and the header lines in order, the user agent
    written ``<user agent>``, each port its placeholder."""
    return [
        {
            "method": request.method,
            "target": ports.written(request.target),
            "headers": [
                [name, PROXY_USER_AGENT if name == "user-agent" else ports.written(value)]
                for name, value in request.lines
            ],
        }
        for request in seen
    ]


def closed_port() -> int:
    """A port of 127.0.0.1 nothing listens on."""
    with socket.socket() as held:
        held.bind(("127.0.0.1", 0))
        return held.getsockname()[1]


@dataclass
class Handed:
    """What a source handed on: the messages it emitted, the reactions and
    the owner's commands, as the fixture writes them."""

    emitted: list[InboundMessage] = field(default_factory=list)
    events: list[dict[str, Any]] = field(default_factory=list)
    owner_commands: list[dict[str, Any]] = field(default_factory=list)

    async def emit(self, message: InboundMessage) -> Any:
        self.emitted.append(message)

    def on_event(self, how: str | None) -> Any:
        """The ``on_event`` a case names: one that records, one that records
        and raises, or none."""
        if how is None:
            return None

        def on_event(event: dict[str, Any]) -> None:
            self.events.append(event)
            if how == "raise":
                raise RuntimeError("the host's on_event fails")

        return on_event

    def on_owner_command(self, how: str | None) -> Any:
        """The ``on_owner_command`` a case names, as ``on_event``."""
        if how is None:
            return None

        async def on_owner_command(command: str, event: dict[str, Any]) -> None:
            self.owner_commands.append({"command": command, "event_id": event["id"]})
            if how == "raise":
                raise RuntimeError("the host's on_owner_command fails")

        return on_owner_command


class SharedAuthority(Authority):
    """The authority of a replay, made once: it signed the certificate of
    127.0.0.1 the fakes serve over TLS (``served``)."""

    def __init__(self) -> None:
        super().__init__()
        self.served: ssl.SSLContext = self.serving("127.0.0.1")


class Around:
    """What surrounds a case's source: the fakes' ports, its environment
    with them in place of their placeholders, and the fake proxies, plain
    and over TLS, where the case names an environment."""

    def __init__(self, case: dict[str, Any], fake: RelayFake, authority: SharedAuthority) -> None:
        self.case = case
        self.ports = fake.ports
        self.authority = authority
        self.environment: dict[str, str] = {}
        self.proxies: tuple[Fake, Fake] | None = None
        self._stack = contextlib.AsyncExitStack()

    async def __aenter__(self) -> Around:
        request = self.case["request"]
        self.ports.closed = closed_port()
        if all(attempt.get("refused") is True for attempt in request["attempts"]):
            self.ports.closed = self.ports.relay
        named = request.get("environment")
        if named is None:
            return self
        secure = self.case["config"]["relay_url"].startswith("wss:")
        port = self.ports.tls if secure else self.ports.relay
        replies = proxy_replies(request.get("proxy"), port)
        plain = await self._stack.enter_async_context(Fake())
        over_tls = await self._stack.enter_async_context(Fake(self.authority.served))
        plain.answer(*replies)
        over_tls.answer(*replies)
        self.ports.proxy, self.ports.proxy_tls = plain.port, over_tls.port
        self.proxies = (plain, over_tls)
        pem = str(self.authority.pem)
        self.environment = {
            name: self.ports.placed(value).replace(AUTHORITY_FILE, pem)
            for name, value in named.items()
        }
        return self

    async def __aexit__(self, *_: object) -> None:
        await self._stack.aclose()


def built(case: dict[str, Any], around: Around, handed: Handed) -> tuple[BuzzRelay, Any]:
    """The package's source a case builds, on the fakes' ports, its waits
    the native replay's script and its clock the capture's: with the
    script."""
    request = case["request"]
    arguments = request["source"]
    config = dict(case["config"])
    config["relay_url"] = around.ports.placed(config["relay_url"])
    parser = None
    if arguments.get("parser") == "huddle_announcement_parser":
        parser = huddle_announcement_parser(
            arguments["channel_id"], started_after=arguments.get("started_after")
        )
    on_owner_command = handed.on_owner_command(arguments.get("on_owner_command"))
    # A redirect followed is part of the connection it redirects.
    connections = sum(1 for attempt in request["attempts"] if attempt.get("redirect") is None)
    relay = BuzzRelay(
        BuzzConfig(**config),
        arguments["channel_id"],
        relay_channel_id=arguments["relay_channel_id"],
        parser=parser,
        kinds=arguments.get("kinds"),
        on_event=handed.on_event(arguments.get("on_event")),
        on_owner_command=on_owner_command,
    )
    # The native source is built again as the host's stands, the owner's
    # commands handed on as the source's callback says.
    relay._native, replay = _native._buzz_replaying(
        relay._native, connections, int(CLOCK), READ_TIMEOUT
    )
    return relay, replay


async def session(case: dict[str, Any], authority: SharedAuthority) -> dict[str, Any]:
    """A source's case: its session with a fake relay serving the case's
    attempts, from its start until it is stopped as the case says, or until
    it stops itself; what it gave, as the fixture writes Python's. A source
    that is not built gives its failure."""
    presence = case["config"].get("announce_presence") is not False
    async with (
        RelayFake(case["request"]["attempts"], presence, authority.served) as fake,
        Around(case, fake, authority) as around,
    ):
        # The source reads its environment when it is built and at each
        # connection, as Python's ran in a process started with it.
        with environment(**around.environment):
            handed = Handed()
            try:
                relay, replay = built(case, around, handed)
            except ValueError as error:
                return {"error": {"rust": str(error)}}
            return await _played(case, relay, replay, fake, around, handed)


async def _played(
    case: dict[str, Any],
    relay: BuzzRelay,
    replay: Any,
    fake: RelayFake,
    around: Around,
    handed: Handed,
) -> dict[str, Any]:
    """What `relay` gave of its session with `fake`, ended as the case
    says."""
    ends = case["ends"]
    presence = case["config"].get("announce_presence") is not False
    statuses: list[tuple[str, str | None]] = []
    relay._watch_status(lambda status: statuses.append((status.value, relay._error)))
    told = Told(relay)
    if ends in ("stop at the auth", "stop at the join"):
        replay.hold_answers()
    fake.serve(replay, relay._native.until_handled)
    running = asyncio.ensure_future(relay.start(handed.emit))
    try:
        ending = _ended(ends, relay, replay, fake, presence, running, told)
        await asyncio.wait_for(ending, PATIENCE)
    finally:
        replay.stopped()
        if not running.done():
            running.cancel()
        await asyncio.gather(running, return_exceptions=True)
    ports = around.ports
    health = await relay.healthcheck()
    gave: dict[str, Any] = {
        "connections": await asyncio.wait_for(fake.connections_written(), PATIENCE),
        "waits": [{"seconds": seconds, "from": label} for seconds, label in replay.waits()],
        "statuses": [[status, _written(ports, error)] for status, error in statuses],
        "health": {
            "status": health.status.value,
            "error": _written(ports, health.error),
            "messages_received": health.messages_received,
        },
        "emitted": [message.model_dump(mode="json") for message in handed.emitted],
        "events": handed.events,
        "owner_commands": handed.owner_commands,
    }
    if around.proxies is not None:
        plain, over_tls = around.proxies
        gave["proxied"] = proxied([*plain.seen, *over_tls.seen], ports)
    return gave


def _written(ports: Ports, error: str | None) -> str | None:
    return None if error is None else ports.written(error)


class Told:
    """How many statuses of the native source the package's `relay` took,
    told or not: the native source hands them on as it sets them, and the
    package's takes each in its turn among the events."""

    def __init__(self, relay: BuzzRelay) -> None:
        self.count = 0
        self._changed = asyncio.Event()
        took = relay._statused

        def statused(status: str, error: str | None) -> None:
            took(status, error)
            self.count += 1
            self._changed.set()

        relay._statused = statused  # type: ignore[method-assign]

    async def until(self, count: int) -> None:
        """Returns once the source took `count` statuses."""
        while self.count < count:
            self._changed.clear()
            await self._changed.wait()


async def _ended(
    ends: str,
    relay: BuzzRelay,
    replay: Any,
    fake: RelayFake,
    presence: bool,
    running: asyncio.Future[None],
    told: Told,
) -> None:
    """Waits until the source's session ends as the case says: stopped once
    it settled, or once it sent its AUTH or its join; or by itself. A stop
    comes once the package's source told every status the native source
    handed it, as Python's source tells each as it sets it."""
    if ends == "source":
        await running
        return
    if ends == "stop":
        await replay.finished(presence)
    elif ends == "stop at the auth":
        await fake.until_client_sent("AUTH")
    elif ends == "stop at the join":
        await fake.until_client_sent(KIND_JOIN)
    else:
        raise AssertionError(f"a case that ends otherwise: {ends}")
    await told.until(relay._native.statuses_handed())
    await relay.stop()
    await running


def read(case: dict[str, Any]) -> dict[str, Any]:
    """A reader's case: what the package's reader gave of its event, as the
    fixture writes Python's; what it raised, as a failure."""
    request = case["request"]
    event = request["event"]
    try:
        if case["call"] == "parse_buzz_reaction":
            return {"result": parse_buzz_reaction(event)}
        if case["call"] == "parse_buzz_event":
            message = parse_buzz_event(
                event,
                request["channel_id"],
                own_pubkey=request.get("own_pubkey"),
                ignore_own=request.get("ignore_own", True),
            )
        else:
            # The native reader of a huddle's announcement, which the
            # package's module does not name (RoomKit's is in
            # ``roomkit.sources``).
            parsed = _provider._read(
                "relay",
                "huddle_announcement_parser",
                event,
                channel_id=request["channel_id"],
                own_pubkey=request.get("own_pubkey"),
                started_after=request.get("started_after"),
            )
            message = None if parsed is None else InboundMessage.model_validate(parsed)
    except Exception as error:
        return {"error": {"rust": str(error)}}
    return {"result": None if message is None else message.model_dump(mode="json")}


def _form(value: Any) -> str:
    """What `value` says: Python's failure, the package's, or an answer."""
    if isinstance(value, dict) and len(value) == 1 and isinstance(value.get("error"), dict):
        if "class" in value["error"]:
            return "python failed"
        if "rust" in value["error"]:
            return "failed"
    return "answer"


def _same(expected: Any, given: Any) -> bool:
    """Whether two JSON values are equal as the Rust replay compares them:
    a number is not a boolean, an integer not a float; an object's members
    in any order."""
    if type(expected) is not type(given):
        return False
    if isinstance(expected, dict):
        return expected.keys() == given.keys() and all(
            _same(member, given[name]) for name, member in expected.items()
        )
    if isinstance(expected, list):
        return len(expected) == len(given) and all(
            _same(item, other) for item, other in zip(expected, given, strict=True)
        )
    return bool(expected == given)


def _differ(at: str, expected: Any, given: Any, found: list[str]) -> None:
    """Every way `given` differs from `expected`, what Python gave, at the
    path `at`, in the Rust replay's words."""
    expected_form, given_form = _form(expected), _form(given)
    if expected_form == "python failed":
        if given_form != "failed":
            failed = expected["error"]["class"]
            found.append(f"{at}: an answer where Python fails ({failed}): {_text(given)}")
        return
    if given_form == "failed":
        found.append(f"{at}: a failure where Python answers: {given['error']['rust']}")
        return
    if not (isinstance(expected, dict) and isinstance(given, dict)):
        if not _same(expected, given):
            found.append(f"{at} is {_text(given)}, where Python gives {_text(expected)}")
        return
    for name, member in expected.items():
        under = f"{at}.{name}" if at else name
        if name in given:
            _differ(under, member, given[name], found)
        else:
            found.append(f"{under}: nothing where Python gives {_text(member)}")
    for name, member in given.items():
        if name not in expected:
            under = f"{at}.{name}" if at else name
            found.append(f"{under}: {_text(member)} where Python gives none")


def offers_set_apart(case: dict[str, Any], wrong: list[str]) -> int:
    """Takes the extensions each connection of the source `case` offered out
    of what Python gave, and returns how many connections it took them
    from; an offer other than websockets' is wrong. What the native source
    offers stays to compare: Python's offer set apart, it is none."""
    connections = case["expected"].get("connections", [])
    for connection in connections:
        offered = connection.pop("extensions", None)
        if offered != PYTHON_OFFERS:
            wrong.append(f"{case['name']}: Python offered {offered!r}, not {PYTHON_OFFERS!r}")
    return len(connections)


async def every_inbound() -> tuple[dict[str, int], list[str]]:
    """Replays every source and reader case: how many give what Python gave
    or what the Rust replay names, how many are the crate's alone, how many
    connections of Python's offered compression, set apart, and what is
    wrong, case by case."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    authority = SharedAuthority()
    try:
        for case in fixture("inbound")["cases"]:
            if case["call"] in URL_READERS:
                counts["the crate's"] += 1
                continue
            if case["call"] in SESSIONS:
                counts["connections offering compression"] += offers_set_apart(case, wrong)
                try:
                    given = await session(case, authority)
                except TimeoutError:
                    wrong.append(f"{case['name']}: the session does not end")
                    continue
            else:
                given = read(case)
            found: list[str] = []
            _differ("", case["expected"], given, found)
            judged(case["name"], found, NAMED_SESSIONS, counts, wrong)
    finally:
        authority.close()
    return dict(counts), wrong
