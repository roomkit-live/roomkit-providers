#!/usr/bin/env python3
"""Write what RoomKit's Python Buzz provider posts and what its relay source
exchanges and reads, case by case, in two fixtures:

- ``python_buzz_cases.json``: each case builds ``BuzzProvider(source)`` over
  a ``BuzzRelaySource`` started on a fake Buzz relay (``buzz_fake.py``: its
  HTTP bridge and its WebSocket on one port of 127.0.0.1, nothing leaving
  this script), as an integrator does, and calls ``send``,
  ``send_reaction`` or ``remove_reaction`` once; it records the
  configuration, the request, each request to the bridge (NIP-98's event
  decoded, the body's event) and the answer the fake gave it, and the
  ``ProviderResult`` Python gave (``buzz_cases.py``);
- ``python_buzz_inbound_cases.json``: each case starts a source on the fake
  relay and records every frame of each WebSocket connection (NIP-42's
  AUTH, the join, the presence, the REQ and its filter, the relay's
  events, the stop), what the source did with the relay's events (the
  ``InboundMessage`` it emitted, the reactions it handed ``on_event``, the
  owner commands it handed ``on_owner_command``), the statuses it went
  through and the waits it took; and what the readers
  (``parse_buzz_event``, ``parse_buzz_reaction``,
  ``huddle_announcement_parser``) make of an event
  (``buzz_inbound_cases.py``).

What differs at each run is written so a replay compares the rest. An event
buzzkit signs for the client (an AUTH, a join, a presence, a leave, a
message, a reaction, NIP-98's) carries an id, a Schnorr signature drawn with
random auxiliary data, and the machine's clock: the generator checks that
the id is NIP-01's hash of the event's fields, that buzzkit
(``_native.verify_event``) verifies the signature, and that ``created_at``
lies within the run, then writes ``"<id>"``, ``"<sig>"`` and ``"<now>"``.
NIP-98's nonce (checked to be a UUID) is written ``"<nonce>"`` and its
``payload`` tag (checked to be the SHA-256 of the body) ``"<body sha256>"``.
The id the fake's answer echoes, and the ``provider_message_id`` Python
took from it, are written ``"<posted id>"``: a reference to the id of the
event the request posted, not a value; a relay's OK names the client's event
it answers ``"<answered id>"``. The fake's port is written ``<port>``. A
replay checks the same of what it signs, and compares the rest.

The events the fake relay sends are fixed: ``buzz_events.py`` signs them
with fixed test keys and no randomness. The source's clock reads the
fixture's (``wire_capture.NOW``), so an owner command is fresh or stale by
the ``created_at`` its case gives it. The source's waits are recorded, not
taken: its backoff between connections (1 s doubled up to 30 s) and its
presence heartbeat (30 s); buzzkit's 20 s waits for an answer of the relay
(an AUTH's OK, an event's OK) and its 20 s HTTP timeout are recorded, and
taken short only where a case's relay or bridge does not answer.

A source case that names an environment (a redirect's or a proxy's) runs in
a process of its own, started with the case's variables, as a process that
reads them is: websockets reads ``WEBSOCKETS_MAX_REDIRECTS`` once, when it
is imported, and the proxy variables at each connection. A variable that
names a fake's port is set once the child's fakes listen, before the source
starts. The child serves the relay on two more ports, one over TLS with a
certificate its own authority signed (``buzz_reach.Authority``), trusted
where the case names ``SSL_CERT_FILE``, and a proxy (``buzz_reach.ProxyFake``)
that answers each CONNECT as the case says.

What a case records depends on the versions it runs on: websockets 17
refuses a relay URL whose credentials do not decode, which 16 connects to.
The script runs in the environment ``buzz_capture_requirements.txt`` pins,
not in RoomKit's lock: it refuses another interpreter, naming each
difference, and writes the pins in both fixtures' header. Build that
environment, with RoomKit from a checkout, then run the script where no
network is reachable::

    uv venv --python 3.12.12 <venv>
    uv pip install --python <venv> --link-mode=copy --no-deps \
        -r scripts/buzz_capture_requirements.txt -e <roomkit>
    scripts/no-network.sh <venv>/bin/python scripts/generate_buzz_cases.py

Two runs write byte-identical fixtures.
"""

from __future__ import annotations

import asyncio
import json
import logging
import os
import socket
import sys
from collections.abc import Callable
from contextlib import aclosing, contextmanager
from pathlib import Path
from typing import Any

import buzz_cases
import buzz_inbound_cases
import buzzkit
import buzzkit.client
import httpx
import roomkit.sources.buzz
import websockets
from buzz_events import CHANNEL
from buzz_fake import (
    JOIN,
    Attempt,
    Fake,
    Raw,
    Script,
    Window,
    named,
    without_ports,
    written_frames,
    written_request,
)
from buzz_inbound_cases import ReaderCase, SourceCase
from buzz_reach import Authority, Ports, ProxyFake
from capture_pins import pins_header
from roomkit.models.event import ChannelData
from roomkit.providers.buzz import BuzzConfig, BuzzProvider
from roomkit.sources.base import SourceStatus
from roomkit.sources.buzz import (
    BuzzRelaySource,
    huddle_announcement_parser,
    parse_buzz_event,
    parse_buzz_reaction,
)
from sms_capture import QUESTIONED_NOTE
from websockets.proxy import parse_proxy
from websockets.uri import parse_uri
from wire_capture import Case, Clock, case_form, delivered_event, error_form, fixture_of, write

REPOSITORY = Path(__file__).resolve().parent.parent
FIXTURES = REPOSITORY / "crates/roomkit-providers-buzz/tests/fixtures"
GENERATOR = "scripts/generate_buzz_cases.py"
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/buzz_capture_requirements.txt"

# How long the generator waits for what a case expects of the source.
DEADLINE = 10.0
# The wait buzzkit takes in place of its own where the relay or the bridge
# does not answer.
SHORT = 0.2

# -- The waits, recorded ---------------------------------------------------------------------


class Pace:
    """The waits of one case: each recorded, in order; the backoff taken at
    once while the case scripts another connection, held after the last
    until the source stops; the presence heartbeat held until the case lets
    one beat through. ``connections`` counts the source's connections, a
    redirect followed being part of the one it redirects."""

    def __init__(self, connections: int) -> None:
        self.waits: list[dict[str, Any]] = []
        self.connections = connections
        self.backoffs = 0
        self.heartbeats = 0
        self.beats = asyncio.Semaphore(0)
        self.stopping = asyncio.Event()

    async def taken(self, caller: str, seconds: float) -> None:
        if caller == "_presence_loop":
            self.waits.append({"seconds": float(seconds), "from": "the presence heartbeat"})
            self.heartbeats += 1
            await self.beats.acquire()
            return
        if caller != "_wait_to_reconnect":
            raise AssertionError(f"a wait of {seconds} s from {caller}")
        self.waits.append({"seconds": float(seconds), "from": "the reconnection backoff"})
        self.backoffs += 1
        if self.backoffs >= self.connections:
            await self.stopping.wait()

    def elapsed(self, caller: str, seconds: float) -> None:
        source = {"connect": "the AUTH's OK", "publish": "an event's OK"}.get(caller)
        if source is None:
            raise AssertionError(f"a timeout of {seconds} s in {caller}")
        self.waits.append({"seconds": float(seconds), "from": f"buzzkit's wait for {source}"})


class SourceWaits:
    """The ``asyncio`` module as ``roomkit.sources.buzz`` reads it: its
    ``sleep`` and the reconnection backoff's ``wait_for`` recorded in the
    case's ``Pace`` and not taken."""

    def __init__(self) -> None:
        self.pace = Pace(1)

    def __getattr__(self, name: str) -> Any:
        return getattr(asyncio, name)

    def sleep(self, delay: float, result: Any = None) -> Any:
        return self.pace.taken(sys._getframe(1).f_code.co_name, delay)

    # asyncio.wait_for's own signature, which the source calls.
    async def wait_for(self, awaited: Any, timeout: float) -> Any:  # noqa: ASYNC109
        """The source's backoff, a wait for its stop (RMK-2408): over at the
        stop, as the source's own is, or once ``Pace`` let the backoff
        elapse, which raises ``TimeoutError`` as ``asyncio.wait_for``
        does."""
        stopped = asyncio.ensure_future(awaited)
        paced = asyncio.ensure_future(self.pace.taken(sys._getframe(1).f_code.co_name, timeout))
        done, pending = await asyncio.wait({stopped, paced}, return_when=asyncio.FIRST_COMPLETED)
        for task in pending:
            task.cancel()
        await asyncio.gather(*pending, return_exceptions=True)
        if stopped in done:
            return stopped.result()
        paced.result()
        raise TimeoutError


class ClientWaits:
    """The ``asyncio`` module as ``buzzkit.client`` reads it: its
    ``wait_for`` takes the wait buzzkit gives, or ``SHORT`` in a case whose
    relay leaves a frame unanswered, and records it when it elapsed. In a
    case the generator stops before its session settles, a wait is
    ``held``: it elapses once the source is stopped, unless its answer
    came first."""

    def __init__(self, source_waits: SourceWaits) -> None:
        self._source_waits = source_waits
        self.short = False
        self.held: asyncio.Event | None = None

    def __getattr__(self, name: str) -> Any:
        return getattr(asyncio, name)

    # asyncio.wait_for's own signature, which buzzkit calls.
    async def wait_for(self, awaited: Any, timeout: float) -> Any:  # noqa: ASYNC109
        caller = sys._getframe(1).f_code.co_name
        if self.held is not None:
            return await self._held(awaited, seconds=timeout, caller=caller, held=self.held)
        try:
            return await asyncio.wait_for(awaited, SHORT if self.short else timeout)
        except TimeoutError:
            self._source_waits.pace.elapsed(caller, timeout)
            raise

    async def _held(self, awaited: Any, *, seconds: float, caller: str, held: asyncio.Event) -> Any:
        answer = asyncio.ensure_future(awaited)
        stopped = asyncio.ensure_future(held.wait())
        await asyncio.wait({answer, stopped}, return_when=asyncio.FIRST_COMPLETED)
        if answer.done():
            stopped.cancel()
            return answer.result()
        answer.cancel()
        self._source_waits.pace.elapsed(caller, seconds)
        raise TimeoutError


class Bridge:
    """The ``httpx`` module as ``buzzkit.client`` reads it: each client it
    makes records the timeout buzzkit gives it, takes ``SHORT`` where the
    case's bridge holds its answer, and, where the case's connection is
    refused, records the request as httpx sends it."""

    def __init__(self, window: Window) -> None:
        self.window = window
        self.timeouts: list[dict[str, float | None]] = []
        self.short = False
        self.refused: list[dict[str, Any]] | None = None

    def __getattr__(self, name: str) -> Any:
        return getattr(httpx, name)

    def AsyncClient(self, *args: Any, timeout: float, **kwargs: Any) -> httpx.AsyncClient:  # noqa: N802
        hooks = {"request": [self._sent]} if self.refused is not None else {}
        given = SHORT if self.short else timeout
        # A client the environment does not let build sends nothing: no
        # timeout of it is recorded.
        client = httpx.AsyncClient(*args, timeout=given, event_hooks=hooks, **kwargs)
        self.timeouts.append(httpx.Timeout(timeout).as_dict())
        return client

    async def _sent(self, request: httpx.Request) -> None:
        if self.refused is None:
            return
        body = request.read()
        written = written_request(
            request.method, str(request.url), request.headers, body, self.window
        )
        self.refused.append({"request": written, "response": {"failure": "connection refused"}})


# -- A started source -------------------------------------------------------------------------


async def until(
    check: Callable[[], bool], what: str, task: asyncio.Task[Any] | None = None
) -> None:
    """Wait until ``check()`` holds; fail after ``DEADLINE``, or when the
    source's task ended first."""
    deadline = asyncio.get_running_loop().time() + DEADLINE
    while not check():
        if task is not None and task.done():
            task.result()
            if check():
                return
            raise AssertionError(f"the source stopped before {what}")
        if asyncio.get_running_loop().time() > deadline:
            raise AssertionError(f"no {what}")
        await asyncio.sleep(0.002)


def buzz_config(config: dict[str, Any], ports: Ports) -> BuzzConfig:
    """The ``BuzzConfig`` of a case's configuration: all but the source's
    state and the environment, the relay URL naming the fakes' ports."""
    given = {key: value for key, value in config.items() if key not in ("source", "environment")}
    given["relay_url"] = ports.placed(given["relay_url"])
    return BuzzConfig(**given)


class Handled:
    """How many relay events the source took from its subscription and
    handled: counted when it asks for the next one. The subscription is
    closed with its counter, as the source's loop would close it, so its
    ``CLOSE`` goes out as it would."""

    def __init__(self, client: Any) -> None:
        self.count = 0
        subscribe = client.subscribe_channel

        async def subscribe_channel(*args: Any, **kwargs: Any) -> Any:
            async with aclosing(subscribe(*args, **kwargs)) as events:
                async for event in events:
                    yield event
                    self.count += 1

        client.subscribe_channel = subscribe_channel


def settled(script: Script, connection: Any, config: BuzzConfig, pace: Pace) -> Callable[[], bool]:
    """Whether the session of ``connection`` is settled: its REQ answered
    and, for a source that announces its presence, its presence sent and
    the heartbeat's wait that follows each presence asked for; or the
    connection ended."""

    def check() -> bool:
        if connection.ended:
            return True
        if connection.requests < 1:
            return False
        if not config.announce_presence:
            return True
        presences = sum(each.presences for each in script.connections)
        return connection.presences >= 1 and pace.heartbeats >= presences

    return check


async def connected(script: Script, number: int, task: asyncio.Task[Any]) -> Any:
    """The ``number``-th connection the fake took (from 0)."""
    await until(lambda: len(script.connections) > number, f"connection {number + 1}", task)
    return script.connections[number]


# -- A send case ------------------------------------------------------------------------------


async def called(provider: BuzzProvider, request: dict[str, Any]) -> dict[str, Any]:
    """What the method ``request`` names returned, as JSON."""
    if request["method"] == "send":
        event = delivered_event(request["content"])
        if request["thread_id"] is not None:
            channel_data = ChannelData(thread_id=request["thread_id"])
            event = event.model_copy(update={"channel_data": channel_data})
        result = await provider.send(event, request["to"])
    elif request["method"] == "send_reaction":
        result = await provider.send_reaction(request["target_event_id"], request["emoji"])
    else:
        result = await provider.remove_reaction(request["reaction_event_id"])
    return result.model_dump(mode="json")


def closed_port() -> int:
    """A port of 127.0.0.1 nothing listens on."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


@contextmanager
def posting_in(case: Case) -> Any:
    """The environment a send case's call is made in: this process's, its
    proxy variables those the case's configuration names (none where it
    names no environment), put back after. buzzkit's httpx reads them when
    it builds its client, at each post."""
    kept = dict(os.environ)
    for name in [name for name in kept if name.lower().endswith("_proxy")]:
        del os.environ[name]
    os.environ.update(case.config.get("environment", {}))
    try:
        yield
    finally:
        os.environ.clear()
        os.environ.update(kept)


@contextmanager
def bridge_of(case: Case, client: Any, bridge: Bridge, port: int) -> Any:
    """The bridge a case's first reply asks for: one where nothing listens
    (the client's bridge URL moved to ``port``), one whose answer is held
    (a short timeout), or the fake's."""
    failure = case.replies[0].failure if case.replies else None
    if failure == "connection refused":
        base = client._http
        client._http = f"http://127.0.0.1:{port}"
        bridge.refused = []
        try:
            yield
        finally:
            client._http = base
        return
    bridge.short = failure == "timeout"
    try:
        yield
    finally:
        bridge.short = False


async def send_run(case: Case, fake: Fake, bridge: Bridge, waits: SourceWaits) -> dict[str, Any]:
    """One send case, as the fixture writes it."""
    state = case.config["source"]
    attempts = (Attempt(),) if state == "started" else ()
    script = fake.serve(Script(case.name, case.replies, attempts))
    waits.pace = Pace(1)
    config = buzz_config(case.config, Ports(fake.port))
    source = BuzzRelaySource(config, relay_channel_id=CHANNEL)
    provider = BuzzProvider(source)
    port = closed_port()
    task = None
    if state == "no client":
        source._client = None
    if state == "started":
        task = asyncio.create_task(source.start(no_inbound))
        connection = await connected(script, 0, task)
        await until(settled(script, connection, config, waits.pace), "settled session", task)
    bridge.timeouts.clear()
    with bridge_of(case, source.client, bridge, port), posting_in(case):
        expected = {"result": await called(provider, case.request)}
        script.exchanges.extend(bridge.refused or [])
        bridge.refused = None
    exchanges = script.exchanges
    script.released.set()
    if task is not None:
        await source.stop()
        waits.pace.stopping.set()
        await asyncio.wait_for(task, DEADLINE)
    script.all_asked_for()
    # A post through a proxy nothing listens on reaches no fake: its client
    # was built, and no request is recorded.
    if "environment" in case.config and not exchanges:
        bridge.timeouts.clear()
    if len(bridge.timeouts) != len(exchanges):
        raise AssertionError(
            f"{case.name}: {len(bridge.timeouts)} clients, {len(exchanges)} requests"
        )
    for exchange, timeouts in zip(exchanges, bridge.timeouts, strict=True):
        exchange["request"]["timeouts"] = timeouts
    posted = {posted: "<posted id>" for posted in script.posted if posted}
    turn = {"request": case.request, "exchanges": exchanges, "expected": named(expected, posted)}
    return without_ports(case_form(case, {}, [turn]), {fake.port: "<port>", port: "<port>"})


async def no_inbound(message: Any) -> None:
    raise AssertionError(f"a send case's source emitted {message!r}")


# -- A source case ----------------------------------------------------------------------------


class Heard:
    """What a source handed its callbacks and the kit, in order."""

    def __init__(self) -> None:
        self.emitted: list[dict[str, Any]] = []
        self.events: list[dict[str, Any]] = []
        self.commands: list[dict[str, Any]] = []
        self.statuses: list[list[str | None]] = []
        self._source: BuzzRelaySource | None = None

    def watch(self, source: BuzzRelaySource) -> None:
        """Hear each change of ``source``'s status, as a kit does."""
        self._source = source
        source._watch_status(self.status)

    async def emit(self, message: Any) -> None:
        self.emitted.append(message.model_dump(mode="json"))

    def on_event(self, event: dict[str, Any]) -> None:
        self.events.append(event)

    def failing_on_event(self, event: dict[str, Any]) -> None:
        self.events.append(event)
        raise RuntimeError("the integrator's callback failed")

    async def on_owner_command(self, command: str, event: dict[str, Any]) -> None:
        self.commands.append({"command": command, "event_id": event["id"]})

    async def failing_on_owner_command(self, command: str, event: dict[str, Any]) -> None:
        await self.on_owner_command(command, event)
        raise RuntimeError("the integrator's callback failed")

    def status(self, status: SourceStatus) -> None:
        error = self._source._error if self._source is not None else None
        self.statuses.append([status.value, error])


def built_source(case: SourceCase, config: BuzzConfig, heard: Heard) -> BuzzRelaySource:
    """The source a case names, its callbacks recording into ``heard``."""
    given = case.source
    kwargs: dict[str, Any] = {"relay_channel_id": given["relay_channel_id"]}
    if given.get("kinds") is not None:
        kwargs["kinds"] = given["kinds"]
    if given.get("parser") == "huddle_announcement_parser":
        kwargs["parser"] = huddle_announcement_parser(
            given["channel_id"], started_after=given.get("started_after")
        )
    on_event = {"record": heard.on_event, "raise": heard.failing_on_event}
    if given.get("on_event") is not None:
        kwargs["on_event"] = on_event[given["on_event"]]
    commands = {"record": heard.on_owner_command, "raise": heard.failing_on_owner_command}
    if given.get("on_owner_command") is not None:
        kwargs["on_owner_command"] = commands[given["on_owner_command"]]
    source = BuzzRelaySource(config, given["channel_id"], **kwargs)
    heard.watch(source)
    return source


# What the source sends last on a connection the generator stops it on.
STOPPED_AT = {"stop at the auth": "AUTH", "stop at the join": JOIN}


def sent_by_client(connection: Any, what: str | int) -> Callable[[], bool]:
    """Whether the client sent ``what`` on ``connection``: its AUTH, or an
    event of that kind."""

    def check() -> bool:
        for frame in connection.frames:
            sent = frame.get("client")
            if not isinstance(sent, list) or not sent:
                continue
            if sent[0] == what or sent[0] == "EVENT" and sent[1].get("kind") == what:
                return True
        return False

    return check


async def lived(
    case: SourceCase,
    connection: Any,
    attempt: Attempt,
    pace: Pace,
    handled: Handled,
    task: asyncio.Task[Any],
    made: int,
) -> bool:
    """Send ``attempt``'s live items, each event once the one before was
    handled: whether the source still reads ``connection``, its ``made``-th.
    A raw frame is sent with nothing awaited; the event after it is
    handled, unless the source left the connection: it ended, or the
    source waits to connect again (its reader failed on the frame)."""
    sent = handled.count
    for item in attempt.live:
        if connection.ended or pace.backoffs >= made:
            raise AssertionError(f"{case.name}: an event for a connection the source left")
        if isinstance(item, Raw):
            connection.send_raw(item)
            continue
        connection.send(["EVENT", connection.subscription, item])
        sent += 1
        # An event the source fails on ends its connection instead.
        await until(
            lambda s=sent, c=connection: handled.count >= s or c.ended or pace.backoffs >= made,
            "handled event",
            task,
        )
    return not connection.ended and pace.backoffs < made


async def driven(
    case: SourceCase,
    script: Script,
    source: BuzzRelaySource,
    config: BuzzConfig,
    pace: Pace,
    handled: Handled,
    task: asyncio.Task[Any],
) -> None:
    """Drive each connection of ``case`` as its attempt says, then stop the
    source, or wait for it to stop itself. A redirect the source follows
    leads to its next connection with no backoff between. A case that
    stops the source before its last session settles stops it once the
    source sent what it names."""
    reached = 0
    made = 0
    for at, attempt in enumerate(case.attempts):
        if attempt.redirect is None:
            made += 1
        if not attempt.reaches:
            await until(lambda n=made: pace.backoffs >= n, f"backoff {made}", task)
            continue
        connection = await connected(script, reached, task)
        reached += 1
        if case.ends in STOPPED_AT and at == len(case.attempts) - 1:
            what = STOPPED_AT[case.ends]
            await until(sent_by_client(connection, what), f"the client's {what}", task)
            break
        # A source whose reader failed before the AUTH's OK leaves the
        # connection open, and waits to connect again: its backoff after
        # this connection is the made-th.
        session = settled(script, connection, config, pace)
        await until(lambda n=made, s=session: s() or pace.backoffs >= n, "settled session", task)
        if pace.backoffs >= made:
            continue
        if not await lived(case, connection, attempt, pace, handled, task, made):
            continue
        for _ in range(attempt.beats):
            before = pace.heartbeats
            pace.beats.release()
            await until(lambda b=before: pace.heartbeats > b, "heartbeat", task)
        end(connection, attempt)
        if attempt.ending is not None:
            await until(lambda c=connection: c.ended, "connection end", task)
    if case.ends == "source":
        await asyncio.wait_for(task, DEADLINE)
        return
    if task.done():
        raise AssertionError(f"{case.name}: the source stopped itself")
    await source.stop()
    pace.stopping.set()
    await asyncio.wait_for(task, DEADLINE)


class SourceClock(Clock):
    """The ``time`` module as ``roomkit.sources.buzz`` reads it: the
    capture's stopped clock, and a monotonic clock that moves only as a
    case's connections say they lasted."""

    def __init__(self) -> None:
        self.elapsed = 0.0

    def monotonic(self) -> float:
        return self.elapsed


SOURCE_CLOCK = SourceClock()


def end(connection: Any, attempt: Attempt) -> None:
    """End ``connection`` as ``attempt`` says, once it lasted as long as
    ``attempt`` says."""
    if attempt.ending is None:
        return
    SOURCE_CLOCK.elapsed += attempt.lasts
    how, given = attempt.ending
    if how == "closed":
        connection.send(["CLOSED", connection.subscription, given])
    elif how == "close":
        connection.close(given)
    elif how == "lost":
        connection.drop()
    else:
        raise AssertionError(f"an ending {how}")


async def source_run(
    case: SourceCase,
    fake: Fake,
    waits: SourceWaits,
    client_waits: ClientWaits,
    reach: Reach | None = None,
) -> dict[str, Any]:
    """One source case, as the fixture writes it; a case that names an
    environment, in the child that runs it (``reach``)."""
    script = fake.serve(Script(case.name, (), case.attempts))
    pace = waits.pace = Pace(sum(attempt.redirect is None for attempt in case.attempts))
    stops_early = case.ends in STOPPED_AT
    client_waits.short = script.silent and not stops_early
    client_waits.held = pace.stopping if stops_early else None
    port = closed_port()
    relay_port = port if all(attempt.refused for attempt in case.attempts) else fake.port
    ports = Ports(relay_port, fake.other_port, fake.tls_port, closed=port)
    if reach is not None:
        ports = reach.entered(case, ports)
    config = buzz_config(case.config, ports)
    listener = Heard()
    source = built_source(case, config, listener)
    handled = Handled(source.client)
    task = asyncio.create_task(source.start(listener.emit))
    try:
        await driven(case, script, source, config, pace, handled, task)
    except AssertionError as failure:
        raise AssertionError(f"{case.name}: {failure}") from failure
    client_waits.short = False
    client_waits.held = None
    script.all_asked_for()
    if reach is not None:
        reach.proxy.all_asked_for(case.name)
    health = await source.healthcheck()
    expected = {
        "connections": [
            {**connection.written(), "frames": written_frames(connection.frames, fake.window)}
            for connection in script.connections
        ],
        "waits": pace.waits,
        "statuses": listener.statuses,
        "health": {
            "status": health.status.value,
            "error": health.error,
            "messages_received": health.messages_received,
        },
        "emitted": listener.emitted,
        "events": listener.events,
        "owner_commands": listener.commands,
    }
    left_open(script)
    request: dict[str, Any] = {
        "source": case.source,
        "attempts": [attempt.written() for attempt in case.attempts],
    }
    if case.environment:
        request["environment"] = case.environment
        request["proxy"] = list(case.proxy)
        expected["proxied"] = reach.proxy.taken if reach is not None else []
    written = buzz_inbound_cases.case_form(case, request, expected)
    return without_ports(written, ports.placeholders())


def left_open(script: Script) -> None:
    """Drop the connections the source left open once its case is written:
    buzzkit leaves one open where its reader failed."""
    for connection in script.connections:
        if not connection.ended and connection.writer is not None:
            connection.writer.transport.abort()


class Reach:
    """What a child that runs a case of an environment holds: the run's
    authority and the fake proxy."""

    def __init__(self, authority: Authority, proxy: ProxyFake) -> None:
        self.authority = authority
        self.proxy = proxy

    def entered(self, case: SourceCase, ports: Ports) -> Ports:
        """The case's environment set, its placeholders naming the fakes'
        ports, and the proxy given its script: the ports, the proxy's
        among them."""
        ports = Ports(
            ports.relay,
            ports.other,
            ports.tls,
            self.proxy.port,
            self.proxy.tls_port,
            ports.closed,
        )
        for name, value in case.environment.items():
            os.environ[name] = ports.placed(value, self.authority.file)
        self.proxy.serve(case.proxy)
        secure = str(case.config.get("relay_url", "")).startswith("wss:")
        self.proxy.stand_in = ports.tls if secure else ports.relay
        return ports


async def in_its_environment(case: SourceCase) -> dict[str, Any]:
    """A case of an environment, run in a child started with those of its
    variables that name no fake's port: what it wrote."""
    given = {name: value for name, value in case.environment.items() if "<" not in value}
    child = await asyncio.create_subprocess_exec(
        sys.executable,
        __file__,
        "--case",
        case.name,
        env={**os.environ, **given},
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
    )
    out, err = await asyncio.wait_for(child.communicate(), 120)
    if child.returncode != 0:
        raise AssertionError(f"{case.name}: the child failed:\n{err.decode()}")
    return json.loads(out)


async def child_run(name: str) -> None:
    """Run the case ``name`` in this process, and write what it gave on the
    standard output."""
    quiet()
    window = Window()
    waits, client_waits, _ = patched(window)
    authority = Authority()
    fake = Fake(window)
    await fake.start(authority.serving)
    proxy = ProxyFake(authority.serving)
    await proxy.start()
    [case] = [case for case in buzz_inbound_cases.CASES if case.name == name]
    try:
        written = await source_run(case, fake, waits, client_waits, Reach(authority, proxy))
    finally:
        await fake.close()
        await proxy.close()
        authority.close()
    sys.stdout.write(json.dumps(written))


# -- A reader case ----------------------------------------------------------------------------

READERS: dict[str, Callable[..., Any]] = {
    "parse_buzz_event": lambda event, channel_id, **kwargs: parse_buzz_event(
        event, channel_id, **kwargs
    ),
    "parse_buzz_reaction": lambda event: parse_buzz_reaction(event),
    "huddle_announcement_parser": lambda event, channel_id, own_pubkey, **kwargs: (
        huddle_announcement_parser(channel_id, **kwargs)(event, own_pubkey)
    ),
    "parse_uri": lambda uri: uri_form(uri),
    "parse_proxy": lambda proxy: proxy_form(proxy),
}


def uri_form(uri: str) -> dict[str, Any]:
    """What websockets' ``parse_uri`` makes of the relay URL ``uri``: what
    the connection uses of it, or the words it refuses it with."""
    try:
        parsed = parse_uri(uri)
    except Exception as refused:
        return {"refused": str(refused)}
    return {
        "secure": parsed.secure,
        "host": parsed.host,
        "port": parsed.port,
        "resource_name": parsed.resource_name,
        "user_info": list(parsed.user_info) if parsed.user_info else None,
    }


def proxy_form(proxy: str) -> dict[str, Any]:
    """What websockets' ``parse_proxy`` makes of ``proxy``: what the
    connection uses of it, or the words it refuses it with."""
    try:
        parsed = parse_proxy(proxy)
    except Exception as refused:
        return {"refused": str(refused)}
    return {
        "scheme": parsed.scheme,
        "host": parsed.host,
        "port": parsed.port,
        "username": parsed.username,
        "password": parsed.password,
    }


def reader_run(case: ReaderCase) -> dict[str, Any]:
    """One reader case, as the fixture writes it."""
    try:
        result = READERS[case.call](**json.loads(json.dumps(case.arguments)))
    except Exception as failed:
        expected: dict[str, Any] = {"error": error_form(failed)}
    else:
        dumped = result.model_dump(mode="json") if hasattr(result, "model_dump") else result
        expected = {"result": dumped}
    return buzz_inbound_cases.case_form(case, case.arguments, expected)


# -- The fixtures ------------------------------------------------------------------------------

ENVIRONMENT = (
    "BuzzConfig is built from its keyword arguments, not from_env: BUZZ_PRIVATE_KEY, "
    "NOSTR_PRIVATE_KEY, BUZZ_RELAY_URL and BUZZ_AUTH_TAG are not read. buzzkit's httpx clients "
    "(trust_env) read the proxy and certificate variables, and websockets' connect (proxy=True) "
    "the proxy variables: scripts/no-network.sh runs the capture without them. A source case "
    "that names an environment (request.environment) runs in a process of its own, started "
    "with it: those variables alone are added. A send case that names one "
    "(config.environment) is called with its proxy variables in place of the process's."
)

PLACEHOLDERS = (
    "In an event the client signed (buzzkit, for an AUTH, a join, a presence, a leave, a "
    "message, a reaction, a deletion, NIP-98's): <id> its id, checked to be NIP-01's SHA-256 "
    "of its fields; <sig> its Schnorr signature (random auxiliary data), checked by "
    "buzzkit's verify_event; <now> its created_at (the machine's clock), checked to lie "
    "within the run. In NIP-98's event: <nonce> its nonce tag, checked to be a UUID; <body "
    "sha256> its payload tag, checked to be the SHA-256 of the request's body. <posted id>, "
    "in the bridge's answer and in a result, stands for the id of the event the request "
    "posted (the body's id), which the fake echoes: a replay's fake echoes its own, and its "
    "result names the same. <answered id>, in a relay's OK, stands for the id of the "
    "client's event the OK answers. <port> is the fake's port, where an address names it. "
    "The keys are fixed test keys (buzz_events.py), written as they are."
)

SEND_NOTES = {
    "environment": ENVIRONMENT,
    "placeholders": PLACEHOLDERS,
    "config": (
        "The keyword arguments of BuzzConfig (private_key the agent's test key, hex), the "
        "relay URL naming the fake's port <port>, and source: the BuzzRelaySource the "
        "provider is built on, relay channel the fixture's channel. 'started': started as an "
        "integrator starts it and connected to the fake (its session is the inbound "
        "fixture's subject and is not written here); 'never started'; 'no client': the "
        "source's client taken away (source._client = None), the only way to reach the "
        "provider's buzz_not_ready, since the source makes its client when it is built. "
        "environment, where a case names one: the proxy variables set, in place of the "
        "process's, while the call is made, which buzzkit's httpx reads at each post."
    ),
    "request": (
        "The method called (method) and its arguments: for send, the content of the event "
        "the room delivers (an agent's message in room-1), the channel (to) and the event's "
        "channel_data.thread_id; for send_reaction, the target event and the emoji; for "
        "remove_reaction, the reaction event."
    ),
    "exchanges.request": (
        "What Python posted to the bridge, request by request: the method, the whole URL, "
        "the headers authorization (NIP-98's scheme and its event decoded from base64), "
        "content-type, accept and user-agent (httpx's), each null where not sent, and the "
        "event the body holds. timeouts holds, in seconds, the limits of the httpx client "
        "buzzkit makes for the request. A refused connection's request is written as httpx "
        "sent it."
    ),
    "exchanges.response": (
        "What the fake answered: the status, its headers, the body as json or text. failure "
        "stands for no answer: connection refused (nothing listens), timeout (the request is "
        "read and never answered; buzzkit's 20 s timeout taken as 0.2 s), the connection is "
        "lost (read, then dropped), the connection is reset (read, then reset)."
    ),
    "expected": (
        "result is the ProviderResult the call returned, dumped as JSON: the provider "
        "catches every failure into a result, so no call raises."
    ),
}

INBOUND_NOTES = {
    "environment": ENVIRONMENT,
    "placeholders": PLACEHOLDERS,
    "config": (
        "The keyword arguments of BuzzConfig, as in the send fixture, the relay URL naming "
        "<port> (a closed port where every connection is refused), or <tls port>, the fake "
        "relay's port over TLS."
    ),
    "request": (
        "For a source case: source, the arguments of BuzzRelaySource (channel_id, "
        "relay_channel_id, kinds, the huddle parser and its started_after, and on_event and "
        "on_owner_command: 'record', a callback that records, 'raise', one that records and "
        "raises, or null); attempts, what the fake relay does with each connection the "
        "source makes, in order (buzz_fake.Attempt): refused (nothing listens), unreached "
        "(the connection never reaches the relay: what stands before it, a proxy, fails it), "
        "upgrade_refused (the HTTP status, and the location it names where it names one: a "
        "redirect the source does not follow), redirect (the status and the location of a "
        "redirect the source follows: its next connection is the next attempt, with no "
        "backoff between), challenge false (no NIP-42 challenge), auth (its "
        "OK: accepted and its message, or answered false), close_at_auth (the close code "
        "sent in place of the AUTH's OK), at_challenge (a raw frame sent in place of the "
        "challenge), at_auth (a raw frame sent in place of the AUTH's "
        "OK), answers (the OK per kind of the events the client publishes, or in its "
        "place: closes, a close frame and its code; resets, the connection reset; writes, "
        "bytes written as they are, in hex), stored (the "
        "events sent after REQ, before EOSE), live (the events sent once the session "
        "settled, one at a time, each once the one before was handled; a raw item is a "
        "frame sent as it is written, its text, or a NOTICE of its size in bytes, padded "
        "with x, with nothing awaited), beats (the presence heartbeats let "
        "through), ending (closed: a CLOSED of the subscription and its reason; close: a "
        "close frame and its code; lost: the TCP connection dropped), lasts (the seconds the "
        "source's monotonic clock reads the connection as lasting, passed as its ending is "
        "played; none pass otherwise). The last connection "
        "that does not end stays until the source is stopped (source.stop()), unless "
        "ends is 'source': the source stopped itself; 'stop at the auth' and 'stop at the "
        "join' stop it once it sent its AUTH or its join (kind 9000) on its last "
        "connection, buzzkit's waits for an answer held until it is stopped. A connection "
        "the source left open is dropped once its case is written. environment, the "
        "variables the "
        "source's process is given: <port>, <other port> and <tls port> name the fake "
        "relay's ports (the second a redirect may name, the third over TLS), <proxy port> "
        "and <proxy tls port> the fake proxy's, <closed port> one nothing listens on, "
        "<authority file> the file of the authority the run made for itself, which signed "
        "the certificate of 127.0.0.1 the fakes serve over TLS. proxy, what the fake proxy "
        "does with each CONNECT, in order: tunnel (answers 200 Connection established and "
        "carries the bytes to the address asked for), closes (reads it, closes with no "
        "answer), or a status it refuses it with. For a reader case: the arguments the "
        "reader was called with."
    ),
    "expected": (
        "For a source case: connections, each connection the fake took, the Host its "
        "upgrade named, its path, its Authorization where it sent one, the extensions it "
        "offered (Sec-WebSocket-Extensions) where it offered any, none of which the fake "
        "agrees to, and every frame in the order the fake saw them ({relay: "
        "frame} sent, {client: frame} received, {relay sends: raw} a raw frame sent, the "
        "close frames by who sent them, the "
        "upgrade refused, or answered with a status and a location); the relay sends AUTH "
        "first, and "
        "answers REQ with its stored events and EOSE at once; the client's REQ and its first "
        "presence are sent concurrently, their order not part of what is compared. waits, "
        "each wait the source asked for, in order, recorded and not taken: the reconnection "
        "backoff, the presence heartbeat, and buzzkit's waits for an answer that elapsed. "
        "statuses, each change of the source's status and its error then (its listener's "
        "view, as a kit hears it); the listener does not hear stopped where "
        "BaseSourceProvider.stop set it first, without telling it. health, the source's "
        "healthcheck at the end. "
        "emitted, each InboundMessage emitted, dumped as JSON; events, each dict handed on_event; "
        "owner_commands, each command handed on_owner_command and the id of its event. "
        "proxied, for a case that names an environment: each request the fake proxy read, "
        "in order: its method, its target and its header lines in order, their names in "
        "lower case, websockets' user agent written <user agent>. For a reader case: "
        "result, what it returned (an InboundMessage dumped, a dict, or null), or error, "
        "what it raised."
    ),
}


def fixture(
    notes: dict[str, str], written: list[dict[str, Any]], pinned: dict[str, Any]
) -> dict[str, Any]:
    """The fixture of ``written``, the note on questioned cases added where
    one is, and the environment it was written in (``pinned``)."""
    if any("questioned" in case for case in written):
        notes = {**notes, "questioned": QUESTIONED_NOTE}
    whole = fixture_of(GENERATOR, buzzkit, notes, written, http=httpx)
    whole["websockets_version"] = websockets.__version__
    whole.update(pinned)
    cases = whole.pop("cases")
    return {**whole, "cases": cases}


def quiet() -> None:
    """Keep the loggers to criticals: a warning the source or buzzkit logs is
    no part of what a case gives."""
    for name in ("roomkit", "buzzkit", "websockets", "httpx", "asyncio"):
        logging.getLogger(name).setLevel(logging.CRITICAL)


def patched(window: Window) -> tuple[SourceWaits, ClientWaits, Bridge]:
    """The modules the source and buzzkit read their waits, their clock and
    their HTTP client from, set to the capture's."""
    waits = SourceWaits()
    client_waits = ClientWaits(waits)
    bridge = Bridge(window)
    roomkit.sources.buzz.asyncio = waits  # type: ignore[attr-defined]
    roomkit.sources.buzz.time = SOURCE_CLOCK  # type: ignore[attr-defined]
    buzzkit.client.asyncio = client_waits  # type: ignore[attr-defined]
    buzzkit.client.httpx = bridge  # type: ignore[attr-defined]
    return waits, client_waits, bridge


async def main() -> None:
    pinned = pins_header(PINS_FILE)
    quiet()
    window = Window()
    fake = Fake(window)
    await fake.start()
    waits, client_waits, bridge = patched(window)
    try:
        written = [await send_run(case, fake, bridge, waits) for case in buzz_cases.CASES]
        send_fixture = fixture(SEND_NOTES, written, pinned)
        read = []
        for case in buzz_inbound_cases.CASES:
            if isinstance(case, SourceCase) and case.environment:
                read.append(await in_its_environment(case))
            elif isinstance(case, SourceCase):
                read.append(await source_run(case, fake, waits, client_waits))
            else:
                read.append(reader_run(case))
        inbound_fixture = fixture(INBOUND_NOTES, read, pinned)
    finally:
        await fake.close()
    write(FIXTURES / "python_buzz_cases.json", REPOSITORY, send_fixture, buzzkit, http=httpx)
    write(
        FIXTURES / "python_buzz_inbound_cases.json",
        REPOSITORY,
        inbound_fixture,
        buzzkit,
        http=httpx,
    )


if __name__ == "__main__":
    if sys.argv[1:2] == ["--case"]:
        asyncio.run(child_run(sys.argv[2]))
    else:
        asyncio.run(main())
