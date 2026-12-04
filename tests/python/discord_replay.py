"""The replay of the Discord provider's recorded cases through the Python
package: what the package's bot sent and gave, what its gateway emitted and
handed ``on_event``, and where that differs from what RoomKit's own
provider and source did.

A send case is asked as RoomKit's ``DiscordChannel`` asks it: the gateway is
the package's, connected to a local fake of Discord's gateway that makes
known what the case's gateway did (``discord_gateway``), or never started;
the call is RoomKit's ``send(event, to)`` or ``send_reaction(channel_id,
message_id, emoji)`` of the package's bot, under a telemetry that records
each measure, its requests sent to a local fake of Discord's REST API.
What the bot gives is RoomKit's ``ProviderResult``, written back in the
JSON form the fixture holds; an error RoomKit's own exception, or Python's
``ValueError``.

An inbound case is a dispatch the fake gateway sends a started gateway:
what it emitted, as RoomKit's ``InboundMessage``, and what it handed
``on_event``. The cases of one configuration run in order on one gateway.

The comparison is the Rust replay's (``harness::discord`` of
``crates/roomkit-providers-client``), in its words: the requests, the
waits, the result, the measures, and an error no provider reproduces. A
nonce the bot draws is named ``<nonce>`` where Python's is, one per
message (``named_nonces``); the bot's User-Agent is the package's, where
the fixture holds discord.py's.
"""

from __future__ import annotations

import asyncio
import contextlib
import copy
import dataclasses
import errno
import json
import os
import re
from collections import Counter
from collections.abc import Callable
from dataclasses import dataclass, field
from typing import Any

from discord_gateway import DEADLINE, GatewayFake
from email_replay import Measures
from fake_endpoint import Fake, Seen
from pydantic import TypeAdapter
from replay_cases import (
    CLOCK,
    REFUSED,
    ROOT,
    SHORT_TIMEOUTS,
    _requests_differ,
    _text,
    _waits_differ,
    reply_of,
    set_apart,
)
from roomkit.models.delivery import InboundMessage
from roomkit.models.enums import ChannelType
from roomkit.models.event import ChannelData, EventContent, EventSource, RoomEvent
from roomkit.providers.ai import ProviderError
from roomkit_providers import _native
from roomkit_providers.discord import bot
from sms_replay import judged

FIXTURES = ROOT / "crates/roomkit-providers-discord/tests/fixtures"
# The timeout of a request, in seconds, where a case sets none apart:
# discord.py's session total.
READ_TIMEOUT = 300.0
# How long a driven gateway waits for one more guild before it is ready, in
# place of discord.py's 2 seconds: the fake sends READY and its guilds in
# one write, which the gateway reads whole before it looks at its timer.
GUILD_READY = 0.01
# What stands for a nonce discord.py draws.
NONCE = b"<nonce>"
# Where a body carries a nonce: its digits, the first group.
NONCE_MEMBER = re.compile(rb'"nonce"\s*:\s*"(\d+)"')

# The send cases the Rust replay names, with the start of each difference:
# an exception of discord.py or of aiohttp, which no provider reproduces; a
# connection refused, which the fake serves as a lost one (the request
# read, the connection closed), so that the bot reads a server that
# disconnected, and sends a lookup, a GET, once more, as aiohttp does of a
# lost connection. A connection that cannot be made is said in the
# client's words, not aiohttp's: a difference kept, the maintainer's
# decision (HITL 1e431160). A data: URI of text, which roomkit-rs at the
# pinned revision reads as base64, where Python reads percent-encoded text
# (RFC 2397): roomkit-rs reads it so since RMK-2407, and the bump of the pin
# to it replays these cases as Python. An id that is no Discord id is not
# among them: the package raises Python's ValueError, in its words.
NAMED_SENDS = {
    "a_reaction_to_an_unknown_message": ["a NotFound no provider reproduces"],
    "a_reaction_in_an_unknown_channel": ["a NotFound no provider reproduces"],
    "a_reaction_of_an_unknown_emoji": ["a HTTPException no provider reproduces"],
    "a_reaction_forbidden": ["a Forbidden no provider reproduces"],
    "a_reaction_s_message_read_cut": ["a ClientPayloadError no provider reproduces"],
    "a_reaction_s_answer_cut": ["a ClientPayloadError no provider reproduces"],
    "the_connection_refused": ["the result"],
    "the_channel_read_refused": ["2 requests sent, where Python sent 1", "the result"],
    "a_data_uri_of_percent_encoded_text": [
        "0 requests sent, where Python sent 1",
        "the measures",
        "the result",
    ],
    "a_data_uri_of_text_that_reads_as_base64": ["request 0: its body"],
}

# A connection the capture lost once the request was read.
LOST = "the connection is lost"
# Linux's words of a connection reset, which the fixture, captured there,
# holds.
LINUX_RESET = "[Errno 104] Connection reset by peer"
# This host's words of a connection reset, as the package says them.
HOST_RESET = f"[Errno {errno.ECONNRESET}] {os.strerror(errno.ECONNRESET)}"

# The emoji of the reaction a replay dispatches after a case's frame: once
# ``on_event`` has it, the gateway has handled the case's frame.
SENTINEL = "replay-end"

_CONTENT: TypeAdapter[Any] = TypeAdapter(EventContent)


def fixture(kind: str = "") -> dict[str, Any]:
    """The fixture of `kind`: the sends, or ``inbound``."""
    suffix = f"_{kind}" if kind else ""
    path = FIXTURES / f"python_discord{suffix}_cases.json"
    return json.loads(reset_as_on(path.read_text(encoding="utf-8"), HOST_RESET))


def reset_as_on(captured: str, host: str) -> str:
    """The fixture text `captured` on Linux, with its words of a connection
    reset as `host` says them: each system numbers a reset its own way (54
    on macOS)."""
    return captured.replace(LINUX_RESET, host)


@dataclass
class Replayed:
    """What replaying a send case gave."""

    key: str = ""
    result: Any = None
    error: Exception | None = None
    measures: list[dict[str, Any]] = field(default_factory=list)
    seen: list[Seen] = field(default_factory=list)
    waits: list[float] = field(default_factory=list)
    # Every text the bot, its gateway and what they gave show of
    # themselves: none may hold the token.
    shown: list[str] = field(default_factory=list)
    # As the shared request comparison reads a call.
    request_key: str | None = None


def event_of(content: dict[str, Any], thread_id: str | None) -> RoomEvent:
    """An agent's message of `content` in room-1, whose
    ``channel_data.thread_id`` is `thread_id`, as the capture builds it."""
    source = EventSource(channel_id="agent", channel_type=ChannelType.AI)
    return RoomEvent(
        room_id="room-1",
        source=source,
        content=_CONTENT.validate_python(content),
        channel_data=ChannelData(thread_id=thread_id),
    )


def driven(
    config: bot.DiscordConfig,
    gateway_url: str,
    rest_port: int,
    *,
    read_timeout: float = READ_TIMEOUT,
    guild_ready: float = GUILD_READY,
    **arguments: Any,
) -> tuple[bot.DiscordGateway, bot.DiscordBot, Any]:
    """The package's gateway and bot of `config`, as a replay drives them:
    the gateway connecting to `gateway_url`, ready `guild_ready` seconds
    past its guilds, the bot's requests sent to `rest_port`; with the bot's
    waits.
    The native gateway is built as the package's gateway built its own,
    from its configuration, channel and parser: the replay drives what a
    host's gateway is."""
    gateway = bot.DiscordGateway(config, **arguments)
    provider = bot.DiscordBot(gateway)
    gateway._native, provider._native, waits = _native._discord_replaying(
        gateway._native, gateway_url, guild_ready, "127.0.0.1", rest_port, CLOCK, read_timeout
    )
    return gateway, provider, waits


async def nothing_emitted(message: InboundMessage) -> None:
    raise AssertionError(f"a send case's gateway emitted {message}")


async def started(gateway: bot.DiscordGateway, emit: Any, fake: GatewayFake) -> asyncio.Task[None]:
    """`gateway` started, as the kit starts a source: returns once it
    identified to `fake`, and, where `fake` makes the gateway ready, once
    it is connected: `GUILD_READY` past the guilds the fake sent with READY,
    each of them made known."""
    running = asyncio.create_task(gateway.start(emit))
    await fake.identified()
    if fake.script.ready:
        connected = await asyncio.wait_for(gateway._native.connected(), DEADLINE)
        assert connected, "the gateway did not connect"
    return running


async def stopped(gateway: bot.DiscordGateway, running: asyncio.Task[None]) -> None:
    """`gateway` stopped, and its start returned."""
    await gateway.stop()
    await asyncio.wait_for(running, DEADLINE)


async def called(provider: bot.DiscordBot, asked: dict[str, Any]) -> Any:
    """What the bot's method the request names gave, as the capture writes
    it."""
    if asked["method"] == "send":
        event = event_of(asked["content"], asked["thread_id"])
        result = await provider.send(event, asked["to"])
        return result.model_dump(mode="json")
    await provider.send_reaction(asked["channel_id"], asked["message_id"], asked["emoji"])
    return None


async def replay_send(case: dict[str, Any], session: dict[str, Any], fake: Fake) -> Replayed:
    """Replays the send `case`: its gateway connected to a fake that makes
    known what the case's did, or never started; its bot's requests sent to
    `fake`, which answers with the case's exchanges."""
    config = {name: value for name, value in case["config"].items() if name != "gateway"}
    made_known = case["config"]["gateway"]
    built = bot.DiscordConfig(**config)
    replayed = Replayed(key=config["bot_token"])
    served = served_as_the_rust_replay(case)
    short = SHORT_TIMEOUTS.get(set_apart(served))
    async with contextlib.AsyncExitStack() as stack:
        fake_gateway = None
        if made_known is not None:
            fake_gateway = await stack.enter_async_context(GatewayFake(session, made_known))
        # A gateway never started connects nowhere.
        url = fake_gateway.url if fake_gateway is not None else "ws://127.0.0.1:9"
        gateway, provider, waits = driven(built, url, fake.port, read_timeout=short or READ_TIMEOUT)
        running = None
        if fake_gateway is not None:
            running = await started(gateway, nothing_emitted, fake_gateway)
        measures = Measures()
        provider._telemetry = measures
        fake.answer(*(reply_of(exchange["response"]) for exchange in served["exchanges"]))
        try:
            replayed.result = await called(provider, case["request"])
        except (ProviderError, ValueError) as error:
            replayed.error = error
        replayed.measures = measures.written
        replayed.waits = waits.taken()
        replayed.shown = [
            repr(item) for item in (built, gateway, provider, gateway._native, provider._native)
        ] + [str(replayed.error), repr(replayed.error), _text(replayed.result)]
        await provider.close()
        if running is not None:
            await stopped(gateway, running)
    await fake.served()
    statuses = [exchange["response"].get("status") for exchange in served["exchanges"]]
    replayed.seen = named_nonces(list(fake.seen), statuses)
    return replayed


def served_as_the_rust_replay(case: dict[str, Any]) -> dict[str, Any]:
    """`case` as the fake serves it, as the Rust replay serves it: a
    connection lost once the request was read as one refused, the request
    read, then the connection closed, which the bot reads as a server that
    disconnected, as aiohttp did. The shared replay serves a lost
    connection as a silent one, which a timeout ends."""
    case = copy.deepcopy(case)
    for exchange in case["exchanges"]:
        if exchange["response"].get("failure") == LOST:
            exchange["response"]["failure"] = REFUSED
    return case


def named_nonces(seen: list[Seen], statuses: list[int | None]) -> list[Seen]:
    """The requests `seen`, the nonce each body carries named ``<nonce>``
    where it is the message's, as the Rust replay names it: a number of 64
    bits, written with no leading zero, the first seen since Discord took
    the last message, an answer of success (`statuses`, the case's answers
    in order). A message sent again carries the nonce it was sent with; a
    composite's next part carries one drawn anew, never that of a message
    taken, which Discord would answer with that message (``enforce_nonce``).
    Any other is left as sent, and compared as it is."""
    current: bytes | None = None
    taken: set[bytes] = set()
    named = []
    for at, request in enumerate(seen):
        body = request.body
        for found in reversed(list(NONCE_MEMBER.finditer(body))):
            digits = found.group(1)
            if int(digits) >= 1 << 64 or (len(digits) > 1 and digits.startswith(b"0")):
                continue
            if current is None and digits not in taken:
                current = digits
            if digits == current:
                body = body[: found.start(1)] + NONCE + body[found.end(1) :]
        named.append(dataclasses.replace(request, body=body))
        status = statuses[at] if at < len(statuses) else None
        if current is not None and status is not None and 200 <= status < 300:
            taken.add(current)
            current = None
    return named


def without_python_s_agent(case: dict[str, Any]) -> dict[str, Any]:
    """`case` without the User-Agent discord.py sent: the bot sends the
    package's, which the comparison expects where the fixture holds none."""
    case = copy.deepcopy(case)
    for exchange in case["exchanges"]:
        exchange["request"]["headers"].pop("user-agent", None)
    return case


def differences_of_a_send(case: dict[str, Any], replayed: Replayed) -> list[str]:
    """Every way `replayed` differs from what Python did of `case`."""
    found: list[str] = []
    _requests_differ(without_python_s_agent(case), replayed.key, replayed, found)  # type: ignore[arg-type]
    _waits_differ(case, replayed, found)  # type: ignore[arg-type]
    expected = case["expected"]
    if _text(replayed.measures) != _text(expected.get("measures", [])):
        found.append(f"the measures: {_text(replayed.measures)}")
    failure = expected.get("error")
    if replayed.error is None and failure is None:
        if _text(replayed.result) != _text(expected.get("result")):
            found.append(f"the result: {_text(replayed.result)}")
    elif replayed.error is None:
        found.append(f"a result where Python fails: {replayed.result}, not {failure['class']}")
    elif failure is None:
        found.append(f"a failure where Python answers: {replayed.error!r}")
    elif (
        type(replayed.error).__name__ != failure["class"] or str(replayed.error) != failure["text"]
    ):
        found.append(f"a {failure['class']} no provider reproduces")
    shown = [text for text in replayed.shown if replayed.key in text]
    if shown:
        found.append(f"the token is shown: {shown}")
    return found


async def every_send() -> tuple[dict[str, int], list[str]]:
    """Replays every send case on one fake of the REST API: how many replay
    as Python or as the Rust replay names them, and what is wrong, case by
    case."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    sends = fixture()
    async with Fake() as fake:
        for case in sends["cases"]:
            replayed = await replay_send(case, sends["session"], fake)
            judged(case["name"], differences_of_a_send(case, replayed), NAMED_SENDS, counts, wrong)
    return dict(counts), wrong


def sentinel(sequence: int) -> dict[str, Any]:
    """A reaction dispatched after a case's frame, at its sequence: what
    ``on_event`` is handed of it tells the gateway handled the frame."""
    reaction = {
        "user_id": "1",
        "channel_id": "1",
        "message_id": "1",
        "emoji": {"id": None, "name": SENTINEL},
    }
    return {"op": 0, "s": sequence, "t": "MESSAGE_REACTION_ADD", "d": reaction}


@dataclass
class Received:
    """What a started gateway emitted and handed ``on_event`` since a case
    began."""

    emitted: list[InboundMessage] = field(default_factory=list)
    events: list[dict[str, str]] = field(default_factory=list)
    handled: asyncio.Event = field(default_factory=asyncio.Event)

    async def emit(self, message: InboundMessage) -> None:
        self.emitted.append(message)

    def on_event(self, event: dict[str, str]) -> None:
        if event["emoji"] == SENTINEL:
            self.handled.set()
        else:
            self.events.append(event)

    def given(self) -> dict[str, Any]:
        """What was received, as the fixture writes Python's."""
        return {
            "emitted": [message.model_dump(mode="json") for message in self.emitted],
            "events": self.events,
        }


def by_configuration(cases: list[dict[str, Any]]) -> list[list[dict[str, Any]]]:
    """The cases of each configuration and channel, in the fixture's order:
    those of one run in order on one started gateway."""
    groups: dict[str, list[dict[str, Any]]] = {}
    for case in cases:
        key = _text([case["config"], case["request"]["channel_id"]])
        groups.setdefault(key, []).append(case)
    return list(groups.values())


Parser = Callable[[str, bool], Any]


async def every_dispatch(parser_of: Parser | None = None) -> tuple[dict[str, int], list[str]]:
    """Replays every inbound case: how many emit and hand on what Python
    did, and what is wrong, case by case. `parser_of` makes the parser a
    gateway is given, of its channel and its ``ignore_bots``; none reads
    as RoomKit's default parser does, on the native gateway."""
    counts: Counter[str] = Counter()
    wrong: list[str] = []
    inbound = fixture("inbound")
    async with Fake() as rest:
        for cases in by_configuration(inbound["cases"]):
            first = cases[0]
            config = {k: v for k, v in first["config"].items() if k != "gateway"}
            built = bot.DiscordConfig(**config)
            channel_id = first["request"]["channel_id"]
            received = Received()
            parser = None if parser_of is None else parser_of(channel_id, built.ignore_bots)
            async with GatewayFake(inbound["session"], first["config"]["gateway"]) as fake:
                gateway, _, _ = driven(
                    built,
                    fake.url,
                    rest.port,
                    channel_id=channel_id,
                    parser=parser,
                    on_event=received.on_event,
                )
                running = await started(gateway, received.emit, fake)
                for case in cases:
                    received.emitted.clear()
                    received.events.clear()
                    received.handled.clear()
                    frame = case["request"]["frame"]
                    await fake.dispatch(frame)
                    await fake.dispatch(sentinel(frame["s"]))
                    await asyncio.wait_for(received.handled.wait(), DEADLINE)
                    given = received.given()
                    if _text(given) != _text(case["expected"]):
                        wrong.append(f"{case['name']}: {_text(given)}")
                    counts["as Python"] += 1
                await stopped(gateway, running)
    return dict(counts), wrong
