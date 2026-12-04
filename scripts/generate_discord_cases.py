#!/usr/bin/env python3
"""Write what RoomKit's Python Discord provider sends and what its gateway
source reads, case by case, in two fixtures:

- ``python_discord_cases.json``: each case starts a ``DiscordGatewaySource``
  on a fake of Discord (``discord_fake.py``: its REST API and its gateway on
  127.0.0.1, nothing leaving this script, its objects those of
  ``discord_objects.py``), as an integrator does, builds
  ``DiscordBotProvider(source)`` and calls ``send`` or ``send_reaction``
  once, and records the configuration and what the gateway made known, the
  request, each REST request and the answer the fake gave it, the waits
  discord.py took, and what Python gave, with the measures it wrote on the
  telemetry a channel hands it (``discord_cases.py``);
- ``python_discord_inbound_cases.json``: each case is a dispatch the fake
  gateway sends a connected source (MESSAGE_CREATE, MESSAGE_REACTION_ADD,
  MESSAGE_REACTION_REMOVE), and records the frame, the messages the source
  emitted through its default parser and the reactions it handed
  ``on_event`` (``discord_inbound_cases.py``).

Each fixture also records, under ``session``, what a source and the fake
exchange before any case: the two requests of discord.py's login, the
gateway's URL and frames, and the IDENTIFY discord.py sends (its intents
named); and, as the source stops, the close it sends (``stop_close``, its
code and reason). A guild the cases make known in more than one form, by the channels
it holds, has the ``GUILD_CREATE`` of each form there.

What differs at each run is written so a replay compares the rest: the
nonce discord.py draws for each message (``"<nonce>"``, after a check that
it is the decimal digits of 64 random bits), a multipart's boundary, the
fake's port where Python's words name it (``<port>``), and the platform
IDENTIFY names (``<sys.platform>``). discord.py's waits are recorded, not
taken (``discord_fake.Waits``). No id is minted and no clock is read in what
the provider gives: the objects the fake serves carry the fixture's clock.

Run it where no network is reachable, with the interpreter of a RoomKit
checkout that has its ``discord`` extra (discord.py, aiohttp) installed::

    scripts/no-network.sh <roomkit>/.venv/bin/python scripts/generate_discord_cases.py
"""

from __future__ import annotations

import asyncio
import json
import logging
import socket
from collections.abc import Awaitable, Callable, Iterator
from contextlib import contextmanager
from pathlib import Path
from typing import Any

import aiohttp
import discord
import discord.gateway
import discord.http
import discord_cases
import discord_inbound_cases
import yarl
from capture_pins import pins_header
from discord_fake import GATEWAY, Fake, Session, Waits, timeouts_of, written_request
from roomkit.models.event import ChannelData
from roomkit.providers.discord import DiscordBotProvider, DiscordConfig
from roomkit.sources.base import SourceStatus
from roomkit.sources.discord import DiscordGatewaySource
from sms_capture import QUESTIONED_NOTE
from wire_capture import (
    Case,
    Measures,
    answered,
    case_form,
    delivered_event,
    error_form,
    fixture_of,
    unique_names,
    write,
)

REPOSITORY = Path(__file__).resolve().parent.parent
# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/discord_capture_requirements.txt"
FIXTURES = REPOSITORY / "crates/roomkit-providers-discord/tests/fixtures"
GENERATOR = "scripts/generate_discord_cases.py"

# How long a source may take to connect: discord.py dispatches ready 2 s
# after the last GUILD_CREATE (its guild_ready_timeout).
CONNECTING = 10.0

ENVIRONMENT = (
    "No variable of the environment is read: neither the provider nor the code of discord.py a "
    "case runs reads one, and discord.py makes its aiohttp session without trust_env."
)

SESSION_NOTE = (
    "What a started source and the fake exchange before any case, the same for every case "
    "whose gateway is ready: login, the two REST exchanges of discord.py's login, written as "
    "a case's are; url, the gateway URL discord.py connects to, as Discord's; identify, the "
    "IDENTIFY it sends, the token written <config key> and properties.os (sys.platform) "
    "<sys.platform>; intents, the flags its intents value sets; frames, every frame the fake "
    "gateway sent, in order: HELLO, READY, then a GUILD_CREATE of each guild the case's "
    "gateway names; where the cases make a guild known in more than one form (the channels "
    "it holds), the GUILD_CREATE of each form, in the order of the first case of each. The "
    "fake acknowledges each heartbeat (op 11), which is not written."
)

SEND_NOTES = {
    "environment": ENVIRONMENT,
    "config": (
        "The keyword arguments of DiscordConfig, the token a placeholder, and gateway: what "
        "the fake gateway made known before the call. null for a source never started; ready "
        "false for a source whose gateway sent HELLO and took IDENTIFY but sent no READY; "
        "else guilds, each sent in a GUILD_CREATE: its id, name and channels, each its id, "
        "type (0 a text channel, 4 a category, 14 a directory, which discord.py does not "
        "keep, 15 a forum, 16 a media channel), name and parent. discord.py looks a channel "
        "up there before it asks Discord for it."
    ),
    "session": SESSION_NOTE,
    "request": (
        "The method called (method) and its arguments: for send, the content of the event "
        "the room delivers (an agent's message in room-1), the channel (to, as handed: a "
        "number where the binding held one), and the event's channel_data.thread_id; for "
        "send_reaction, the channel, the message and the emoji."
    ),
    "exchanges.request": (
        "What Python sent, request by request: the method, the whole URL under Discord's "
        "(https://discord.com/api/v10), the body as JSON, or its multipart parts, and the "
        "headers: authorization (the token replaced by <config key>), content-type (without "
        "a multipart's boundary), accept (aiohttp's) and user-agent (discord.py's, naming the "
        "versions of discord.py, Python and aiohttp), each null where it was not sent. Every "
        "nonce discord.py draws (secrets.randbits(64) as its decimal digits, checked) is "
        "written <nonce>, in a payload_json part too, whose text is otherwise as sent. "
        "timeouts holds, in seconds, the limits of the aiohttp session every request runs "
        "under (total and sock_connect: discord.py sets none of its own)."
    ),
    "exchanges.response": (
        "What the fake answered: the status, with the reason phrase aiohttp writes for it, "
        "which discord.py's errors quote; the headers it was given; the body, json or text. "
        "failure stands for no answer: connection refused (nothing listens), timeout (the "
        "request is read and never answered), the connection is lost (the request is read, "
        "then the connection is dropped)."
    ),
    "exchanges.wait": (
        "The wait discord.py took after the exchange, recorded and not taken: the 429's "
        "retry_after (the answer's body), 1 + 2 x the tries already made after a 500, 502, "
        "504 or 524 (the SDK's backoff), or a bucket's reset-after when the answer's "
        "rate-limit headers say it is empty (the answer's headers). A wait of 0 s is none."
    ),
    "expected": (
        "result is what the method returned: send's ProviderResult dumped as JSON, "
        "send_reaction's None as null; error is what it raised. The fake's port is written "
        "<port> in either. No port reproduces Python's classes: a replay compares that it "
        "failed, and its words where it chooses to. measures are the measures the call wrote "
        "on the telemetry it was handed: name, unit and attributes, the value (a duration) left "
        "out."
    ),
}

INBOUND_NOTES = {
    "environment": ENVIRONMENT,
    "config": (
        "The keyword arguments of DiscordConfig, the token a placeholder, and gateway: what "
        "the fake gateway made known before the first case, as in the send fixture. The "
        "cases of one configuration run in order on one connected source."
    ),
    "session": SESSION_NOTE,
    "request": (
        "frame is the dispatch the fake gateway sent the connected source, as sent: op 0, its "
        "sequence s, its event t and its payload d, written as Discord's documentation "
        "describes them. channel_id is the source's channel (DiscordGatewaySource's "
        "channel_id)."
    ),
    "expected": (
        "emitted is every InboundMessage the source emitted for the frame, through its "
        "default parser (parse_discord_message), dumped as JSON; events is every dict it "
        "handed on_event, in order. Both are empty for a frame the source drops."
    ),
}


# -- A started source -----------------------------------------------------------------------


def discord_config(config: dict[str, Any]) -> DiscordConfig:
    """The ``DiscordConfig`` of a case's configuration: all but its
    gateway."""
    return DiscordConfig(**{key: value for key, value in config.items() if key != "gateway"})


async def started(
    source: DiscordGatewaySource, session: Session, emit: Callable[[Any], Awaitable[None]]
) -> asyncio.Task[None]:
    """Start ``source`` as an integrator does, and wait until it is
    connected, or, for a gateway that sends no READY, until it identified."""
    task = asyncio.create_task(source.start(emit))
    ready = bool(session.gateway and session.gateway["ready"])
    deadline = asyncio.get_running_loop().time() + CONNECTING
    while not (source.status == SourceStatus.CONNECTED if ready else session.identified.is_set()):
        if task.done():
            task.result()
            raise AssertionError(f"{session.name}: the source stopped before it was connected")
        if asyncio.get_running_loop().time() > deadline:
            raise AssertionError(f"{session.name}: the source did not connect")
        await asyncio.sleep(0.01)
    return task


async def stopped(source: DiscordGatewaySource, task: asyncio.Task[None], session: Session) -> None:
    """Stop ``source``, and wait until the fake took the end of its
    connection: the close the stop sent, recorded."""
    await source.stop()
    await asyncio.wait_for(task, CONNECTING)
    await asyncio.wait_for(session.ended.wait(), CONNECTING)


def session_record(session: Session) -> dict[str, Any]:
    """What a started source and the fake exchanged before any case."""
    if session.identify is None:
        raise AssertionError(f"{session.name}: no IDENTIFY")
    if session.stop_close is None:
        raise AssertionError(f"{session.name}: no close as the source stopped")
    intents = discord.Intents._from_value(session.identify["d"]["intents"])
    gateway_frames = [
        frame for frame in session.frames if frame["t"] in (None, "READY", "GUILD_CREATE")
    ]
    return {
        "login": session.login,
        "url": f"{GATEWAY}?{session.query}",
        "identify": session.identify,
        "intents": [name for name, enabled in intents if enabled],
        "frames": gateway_frames,
        "stop_close": session.stop_close,
    }


class Sessions:
    """The record of the sessions of a fixture's cases: one, the same for
    every case whose gateway is ready, but the GUILD_CREATE of a guild a
    case makes known in another form (the channels it holds), which the
    record adds once."""

    def __init__(self) -> None:
        self.record: dict[str, Any] | None = None

    def add(self, session: Session) -> None:
        if not (session.gateway and session.gateway["ready"]):
            return
        record = session_record(session)
        if self.record is None:
            self.record = record
            return
        if apart_from_guilds(record) != apart_from_guilds(self.record):
            raise AssertionError(f"{session.name}: a session unlike the others")
        known = self.record["frames"]
        known.extend(
            frame
            for frame in record["frames"]
            if frame["t"] == "GUILD_CREATE" and frame not in known
        )


def apart_from_guilds(record: dict[str, Any]) -> dict[str, Any]:
    """A session's record without its GUILD_CREATE frames."""
    frames = [frame for frame in record["frames"] if frame["t"] != "GUILD_CREATE"]
    return {**record, "frames": frames}


# -- A send case ------------------------------------------------------------------------------


async def called(provider: DiscordBotProvider, request: dict[str, Any]) -> Any:
    """What the method ``request`` names returned, as JSON."""
    if request["method"] == "send":
        event = delivered_event(request["content"])
        if request["thread_id"] is not None:
            channel_data = ChannelData(thread_id=request["thread_id"])
            event = event.model_copy(update={"channel_data": channel_data})
        result = await provider.send(event, request["to"])
        return result.model_dump(mode="json")
    await provider.send_reaction(request["channel_id"], request["message_id"], request["emoji"])
    return None


async def outcome(provider: DiscordBotProvider, request: dict[str, Any]) -> dict[str, Any]:
    """What the call gave, or the error it raised, and the measures it
    wrote on the telemetry it was handed."""
    measures = Measures()
    provider._telemetry = measures
    written: dict[str, Any]
    try:
        written = {"result": await called(provider, request)}
    except Exception as failed:
        written = {"error": error_form(failed)}
    written["measures"] = measures.written
    return written


def closed_port() -> int:
    """A port of 127.0.0.1 nothing listens on."""
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


@contextmanager
def transport_of(case: Case, client: Any, session: Session, port: int) -> Iterator[None]:
    """The transport a case's first reply asks for: a connection refused
    (the API moved to ``port``, where nothing listens, the request written
    as aiohttp held it when it asked for the connection), a session that
    waits 0.2 s for an answer, or the fake as it is."""
    failure = case.replies[0].failure if case.replies else None
    http_session = client.http._HTTPClient__session
    if failure == "connection refused":
        connector = http_session.connector
        connect = connector.connect

        async def refused(request: Any, *args: Any, **kwargs: Any) -> Any:
            # A request of no body (a GET) holds its bytes, one of a body
            # its payload.
            body = request.body
            content = body if isinstance(body, bytes) else await body.as_bytes()
            written = written_request(
                request.method, request.url.raw_path_qs, request.headers, content
            )
            session.exchanges.append({"request": written, "response": answered(case.replies[0])})
            return await connect(request, *args, **kwargs)

        base = discord.http.Route.BASE
        discord.http.Route.BASE = f"http://127.0.0.1:{port}/api/v10"
        connector.connect = refused
        try:
            yield
        finally:
            discord.http.Route.BASE = base
            connector.connect = connect
        return
    if failure == "timeout":
        timeout = http_session._timeout
        http_session._timeout = aiohttp.ClientTimeout(total=0.2)
        try:
            yield
        finally:
            http_session._timeout = timeout
        return
    yield


# How aiohttp's words name an address of the fake: a bare number is left
# alone, as it may be Discord's.
PORT_FORMS = ("127.0.0.1:{}", "port={}", "('127.0.0.1', {})")


def without_ports(error: dict[str, Any], ports: list[int]) -> dict[str, Any]:
    """``error`` with each of ``ports`` written ``<port>`` where its texts
    name an address of the fake."""
    written = {}
    for key, value in error.items():
        for port in ports if isinstance(value, str) else ():
            for form in PORT_FORMS:
                value = value.replace(form.format(port), form.format("<port>"))
        written[key] = value
    return written


async def no_inbound(message: Any) -> None:
    raise AssertionError(f"a send case's source emitted {message!r}")


async def send_run(case: Case, fake: Fake, sessions: Sessions) -> dict[str, Any]:
    """One send case, as the fixture writes it."""
    session = fake.serve(Session(case.name, case.replies, case.config["gateway"]))
    source = DiscordGatewaySource(discord_config(case.config))
    provider = DiscordBotProvider(source)
    port = closed_port()
    if session.gateway is None:
        expected = await outcome(provider, case.request)
    else:
        task = await started(source, session, no_inbound)
        timeouts = timeouts_of(source.client)
        with transport_of(case, source.client, session, port):
            expected = await outcome(provider, case.request)
        session.released.set()
        await stopped(source, task, session)
        session.fill_timeouts(timeouts)
        sessions.add(session)
    session.all_asked_for()
    for given in ("error", "result"):
        if isinstance(expected.get(given), dict):
            expected[given] = without_ports(expected[given], [fake.port, port])
    turn: dict[str, Any] = {"request": case.request, "exchanges": session.exchanges}
    turn["expected"] = expected
    if "error" in expected:
        turn["compare"] = {"exactly": [], "message": "python"}
    return case_form(case, {}, [turn])


# -- An inbound case ---------------------------------------------------------------------------

# The event discord.py dispatches for each gateway event a case sends.
DISPATCHED = {
    "MESSAGE_CREATE": "message",
    "MESSAGE_REACTION_ADD": "raw_reaction_add",
    "MESSAGE_REACTION_REMOVE": "raw_reaction_remove",
}


async def handled() -> None:
    """Wait for every handler discord.py scheduled for a dispatch."""
    pending = [
        task
        for task in asyncio.all_tasks()
        if task.get_name().startswith("discord.py: on_") and not task.done()
    ]
    await asyncio.gather(*pending)


async def inbound_group(
    cases: list[Case], fake: Fake, sessions: Sessions
) -> dict[str, dict[str, Any]]:
    """The cases of one configuration, run in order on one connected
    source, each as the fixture writes it."""
    config, channel_id = cases[0].config, cases[0].request["channel_id"]
    emitted: list[dict[str, Any]] = []
    events: list[dict[str, Any]] = []

    async def emit(message: Any) -> None:
        emitted.append(message.model_dump(mode="json"))

    def on_event(event: dict[str, str]) -> None:
        events.append(event)

    name = f"inbound {json.dumps(config, sort_keys=True)}"
    session = fake.serve(Session(name, (), config["gateway"]))
    source = DiscordGatewaySource(discord_config(config), channel_id, on_event=on_event)
    task = await started(source, session, emit)
    timeouts = timeouts_of(source.client)
    written: dict[str, dict[str, Any]] = {}
    for case in cases:
        if case.config != config or case.request["channel_id"] != channel_id:
            raise AssertionError(f"{case.name}: another configuration in the group")
        emitted.clear()
        events.clear()
        frame = case.request["frame"]
        waiter = source.client.wait_for(DISPATCHED[frame["t"]], timeout=CONNECTING)
        sent = await fake.dispatch(session, frame["t"], frame["d"])
        await waiter
        await handled()
        request = {"frame": sent, "channel_id": channel_id}
        expected = {"emitted": list(emitted), "events": list(events)}
        written[case.name] = case_form(case, {}, [{"request": request, "expected": expected}])
    await stopped(source, task, session)
    session.fill_timeouts(timeouts)
    session.all_asked_for()
    sessions.add(session)
    return written


async def inbound_runs(cases: list[Case], fake: Fake, sessions: Sessions) -> list[dict[str, Any]]:
    """Every inbound case, in the table's order, the cases of each
    configuration run on one source."""
    groups: dict[str, list[Case]] = {}
    for case in cases:
        groups.setdefault(json.dumps(case.config, sort_keys=True), []).append(case)
    written: dict[str, dict[str, Any]] = {}
    for group in groups.values():
        written.update(await inbound_group(group, fake, sessions))
    return [written[case.name] for case in cases]


# -- The fixtures ------------------------------------------------------------------------------


def fixture(
    notes: dict[str, str],
    written: list[dict[str, Any]],
    sessions: Sessions,
    pinned: dict[str, Any],
) -> dict[str, Any]:
    """The fixture of ``written``, its session record before its cases,
    the note on questioned cases added where one is, and the environment it
    was written in (``pinned``)."""
    if any("questioned" in case for case in written):
        notes = {**notes, "questioned": QUESTIONED_NOTE}
    whole = fixture_of(GENERATOR, discord, notes, written, http=aiohttp, pinned=pinned)
    cases = whole.pop("cases")
    return {**whole, "session": sessions.record, "cases": cases}


def quiet() -> None:
    """Keep the loggers to errors: a warning discord.py or the provider
    logs is no part of what a case gives."""
    for name in ("roomkit", "discord", "aiohttp"):
        logging.getLogger(name).setLevel(logging.ERROR)


async def main() -> None:
    pinned = pins_header(PINS_FILE)
    quiet()
    unique_names(discord_cases.CASES)
    unique_names(discord_inbound_cases.CASES)
    fake = Fake()
    await fake.start()
    discord.http.Route.BASE = fake.base
    discord.gateway.DiscordWebSocket.DEFAULT_GATEWAY = yarl.URL(fake.gateway_url)
    discord.http.asyncio = Waits(fake)  # type: ignore[attr-defined]
    try:
        sends = Sessions()
        written = [await send_run(case, fake, sends) for case in discord_cases.CASES]
        send_fixture = fixture(SEND_NOTES, written, sends, pinned)
        inbound = Sessions()
        read = await inbound_runs(discord_inbound_cases.CASES, fake, inbound)
        inbound_fixture = fixture(INBOUND_NOTES, read, inbound, pinned)
    finally:
        await fake.close()
    write(FIXTURES / "python_discord_cases.json", REPOSITORY, send_fixture, discord, http=aiohttp)
    write(
        FIXTURES / "python_discord_inbound_cases.json",
        REPOSITORY,
        inbound_fixture,
        discord,
        http=aiohttp,
    )


if __name__ == "__main__":
    asyncio.run(main())
