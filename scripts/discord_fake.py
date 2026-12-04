"""A fake of Discord on the loopback, for the capture of RoomKit's Python
Discord provider (``generate_discord_cases.py``): its REST API and its
gateway, served by one aiohttp application on 127.0.0.1, at a port of its
own.

discord.py reaches it as it reaches Discord: ``discord.http.Route.BASE``
names the fake's ``/api/v10`` and ``DiscordWebSocket.DEFAULT_GATEWAY`` its
``/``, over plain HTTP. The REST API answers the two requests of a login
(``GET /users/@me``, ``GET /oauth2/applications/@me``) itself, and every
other request with the next reply of the case. The gateway sends HELLO,
takes IDENTIFY, then sends READY and a GUILD_CREATE of each guild the case
makes known (unless the case holds READY back), and afterwards each frame
the case dispatches. Frames are text, uncompressed JSON: discord.py asks for
``compress=zlib-stream`` and reads a text frame as it is. A heartbeat is
acknowledged and not recorded.

The objects it serves are ``discord_objects.py``'s.
"""

from __future__ import annotations

import asyncio
import json
import re
import socket
import struct
import sys
from dataclasses import dataclass, field
from typing import Any

import aiohttp
from aiohttp import web
from discord_objects import application, bot_user, guild_create, ready
from wire_capture import (
    KEY,
    LOST,
    RESET,
    Reply,
    answer,
    answered,
    named_key,
    read_bytes,
    request_form,
)

# Where Discord's REST API is, as discord.py names it, and its path.
DISCORD = "https://discord.com/api/v10"
API = "/api/v10"
GATEWAY = "wss://gateway.discord.gg/"
# What ends a gateway connection, as aiohttp's iteration of a socket ends.
ENDED = (aiohttp.WSMsgType.CLOSE, aiohttp.WSMsgType.CLOSING, aiohttp.WSMsgType.CLOSED)

# The headers of a request the fixture keeps: the token, the body's type,
# what aiohttp accepts by default, and discord.py's User-Agent.
KEPT_HEADERS = ("authorization", "content-type", "accept", "user-agent")

# What stands for the nonce discord.py draws for each message it sends.
NONCE = "<nonce>"

# What stands for the platform discord.py names in IDENTIFY (sys.platform).
PLATFORM = "<sys.platform>"


def login_replies() -> dict[str, Reply]:
    """What the fake answers the two requests of a login, by their path."""
    return {"/users/@me": answer(bot_user()), "/oauth2/applications/@me": answer(application())}


# -- How a request is written -----------------------------------------------------------


@dataclass
class Received:
    """A request the fake received, as ``wire_capture.request_form`` reads
    one: the URL as discord.py names it, the timeouts filled in once the
    client's session is known."""

    method: str
    url: str
    headers: Any
    content: bytes
    extensions: dict[str, Any] = field(default_factory=lambda: {"timeout": {}})


def written_request(method: str, target: str, headers: Any, content: bytes) -> dict[str, Any]:
    """A request as the fixture writes it: its target (its path and query
    as sent) under Discord's URL, the headers ``KEPT_HEADERS`` names (the
    token named ``<config key>``), its body as JSON or its multipart parts,
    the nonce discord.py drew written ``NONCE``. Its ``timeouts`` are
    filled in later (``timeouts_of``)."""
    if not target.startswith(API):
        raise AssertionError(f"a request outside the API: {target}")
    url = DISCORD + target.removeprefix(API)
    kept = {name: headers.get(name) for name in KEPT_HEADERS}
    kept["authorization"] = named_key(kept["authorization"])
    written = request_form(Received(method, url, headers, content), kept)
    body = written["body"]
    if isinstance(body, dict) and "nonce" in body:
        body["nonce"] = drawn_nonce(body["nonce"])
    if isinstance(body, dict) and "multipart" in body:
        for part in body["multipart"]:
            # A part's name as written, quoted (``multipart_form``).
            if part["name"] == '"payload_json"':
                part["text"] = without_nonce(part["text"])
    return written


def drawn_nonce(nonce: Any) -> str:
    """``NONCE``, for a nonce discord.py drew: the decimal digits of
    ``secrets.randbits(64)``."""
    if not (isinstance(nonce, str) and re.fullmatch(r"[0-9]{1,20}", nonce)):
        raise AssertionError(f"a nonce of another form: {nonce!r}")
    if int(nonce) >= 2**64:
        raise AssertionError(f"a nonce past 64 bits: {nonce}")
    return NONCE


def without_nonce(payload_json: str) -> str:
    """The text of a multipart's ``payload_json``, its nonce written
    ``NONCE`` in place, every other byte as sent."""
    nonce = json.loads(payload_json)["nonce"]
    drawn_nonce(nonce)
    written = f'"nonce":"{nonce}"'
    if payload_json.count(written) != 1:
        raise AssertionError(f"the nonce is not written once: {payload_json}")
    return payload_json.replace(written, f'"nonce":"{NONCE}"')


def timeouts_of(client: Any) -> dict[str, float]:
    """The timeouts of every request of ``client``, in seconds: those of
    its aiohttp session, which discord.py makes with aiohttp's own and
    gives no request others. A limit the session leaves unset is not
    written."""
    timeout = client.http._HTTPClient__session.timeout
    limits = ("total", "connect", "sock_read", "sock_connect")
    return {name: float(getattr(timeout, name)) for name in limits if getattr(timeout, name)}


# -- What the fake serves one case, and records of it -----------------------------------


@dataclass
class Session:
    """What the fake serves one case and records of it: the case's replies
    and the gateway it makes known (``None`` for a source never started)."""

    name: str
    replies: tuple[Reply, ...]
    gateway: dict[str, Any] | None
    login: list[dict[str, Any]] = field(default_factory=list)
    exchanges: list[dict[str, Any]] = field(default_factory=list)
    # What the client asked of the gateway: the query of its URL, and its
    # IDENTIFY, the token and the platform written as placeholders.
    query: str | None = None
    identify: dict[str, Any] | None = None
    # Every frame the gateway sent, in order, the heartbeats' acks left out.
    frames: list[dict[str, Any]] = field(default_factory=list)
    unexpected: list[str] = field(default_factory=list)
    identified: asyncio.Event = field(default_factory=asyncio.Event)
    # What a reply that holds its answer back waits for.
    released: asyncio.Event = field(default_factory=asyncio.Event)
    socket: web.WebSocketResponse | None = None
    sequence: int = 0
    # The close the client sent as its source stopped: its code and reason.
    stop_close: dict[str, Any] | None = None
    ended: asyncio.Event = field(default_factory=asyncio.Event)

    def all_asked_for(self) -> None:
        if self.unexpected:
            raise AssertionError(f"{self.name}: {self.unexpected}")
        if len(self.exchanges) != len(self.replies):
            raise AssertionError(f"{self.name}: {len(self.replies)} replies, not all asked for")

    def fill_timeouts(self, timeouts: dict[str, float]) -> None:
        for exchange in [*self.login, *self.exchanges]:
            exchange["request"]["timeouts"] = timeouts


def identified_as(frame: dict[str, Any]) -> dict[str, Any]:
    """IDENTIFY as the fixture writes it: the token and the platform
    (``sys.platform``, the machine's) as placeholders."""
    written = json.loads(json.dumps(frame))
    data = written["d"]
    if data["token"] != KEY or data["properties"]["os"] != sys.platform:
        raise AssertionError(f"an IDENTIFY of another token or platform: {data['properties']}")
    data["token"] = "<config key>"
    data["properties"]["os"] = PLATFORM
    return written


class Fake:
    """Discord's REST API and gateway, on 127.0.0.1, one case at a time."""

    def __init__(self) -> None:
        self.session: Session | None = None
        self.port = 0
        self._runner: web.AppRunner | None = None

    async def start(self) -> None:
        app = web.Application()
        app.router.add_route("GET", "/", self._gateway)
        app.router.add_route("*", API + "/{tail:.*}", self._rest)
        self._runner = web.AppRunner(app, access_log=None)
        await self._runner.setup()
        site = web.TCPSite(self._runner, "127.0.0.1", 0)
        await site.start()
        self.port = self._runner.addresses[0][1]

    async def close(self) -> None:
        if self._runner is not None:
            await self._runner.cleanup()

    @property
    def base(self) -> str:
        return f"http://127.0.0.1:{self.port}{API}"

    @property
    def gateway_url(self) -> str:
        return f"ws://127.0.0.1:{self.port}/"

    def serve(self, session: Session) -> Session:
        self.session = session
        return session

    def current(self) -> Session:
        if self.session is None:
            raise AssertionError("a request with no case served")
        return self.session

    # -- The REST API --

    async def _rest(self, request: web.Request) -> web.StreamResponse:
        session = self.current()
        content = await request.read()
        # The request's target as it came on the wire: aiohttp's client
        # sends a ':' discord.py had percent-encoded as it is.
        written = written_request(request.method, request.raw_path, request.headers, content)
        path = request.raw_path.removeprefix(API)
        login = login_replies()
        if request.method == "GET" and path in login:
            reply = login[path]
            session.login.append({"request": written, "response": answered(reply)})
            return response_of(reply)
        at = len(session.exchanges)
        if at >= len(session.replies):
            session.unexpected.append(
                f"{request.method} {path}: a request more than the case answers"
            )
            return response_of(answer({"message": "not in the case", "code": 0}, 400))
        reply = session.replies[at]
        session.exchanges.append({"request": written, "response": answered(reply)})
        if reply.failure == "timeout":
            await session.released.wait()
        if reply.failure == LOST:
            request.transport.abort()
        if reply.failure == RESET:
            reset(request)
        if reply.failure is not None:
            return web.Response(status=504)
        if reply.chunks is not None:
            return await cut(request, reply)
        return response_of(reply)

    # -- The gateway --

    async def _gateway(self, request: web.Request) -> web.StreamResponse:
        session = self.current()
        session.query = request.query_string
        socket = web.WebSocketResponse()
        await socket.prepare(request)
        session.socket = socket
        await self._send(
            session, {"op": 10, "s": None, "t": None, "d": {"heartbeat_interval": 41250}}
        )
        while True:
            received = await socket.receive()
            if received.type is aiohttp.WSMsgType.CLOSE:
                session.stop_close = {"code": received.data, "reason": received.extra or ""}
            if received.type in ENDED:
                session.ended.set()
                break
            if received.type != aiohttp.WSMsgType.TEXT:
                session.unexpected.append(f"a gateway frame of type {received.type}")
                continue
            frame = json.loads(received.data)
            if frame["op"] == 1:
                await socket.send_str(json.dumps({"op": 11, "s": None, "t": None, "d": None}))
            elif frame["op"] == 2:
                await self._identified(session, frame)
            else:
                session.unexpected.append(f"a gateway frame of op {frame['op']}")
        return socket

    async def _identified(self, session: Session, frame: dict[str, Any]) -> None:
        session.identify = identified_as(frame)
        gateway = session.gateway or {}
        if gateway.get("ready"):
            await self.dispatch(session, "READY", ready(gateway))
            for guild in gateway["guilds"]:
                await self.dispatch(session, "GUILD_CREATE", guild_create(guild))
        session.identified.set()

    async def dispatch(self, session: Session, event: str, data: dict[str, Any]) -> dict[str, Any]:
        """Send the dispatch of ``event``, ``data`` its payload: the frame
        sent, as the fixture writes it."""
        session.sequence += 1
        return await self._send(session, {"op": 0, "s": session.sequence, "t": event, "d": data})

    async def _send(self, session: Session, frame: dict[str, Any]) -> dict[str, Any]:
        if session.socket is None:
            raise AssertionError("no gateway connection")
        await session.socket.send_str(json.dumps(frame))
        session.frames.append(frame)
        return frame


def reset(request: web.Request) -> None:
    """Closes the connection of ``request`` with no linger: the client reads
    a reset."""
    held = request.transport.get_extra_info("socket")
    held.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
    request.transport.abort()


async def cut(request: web.Request, reply: Reply) -> web.StreamResponse:
    """The answer ``reply`` writes in chunks, its head and each of its
    chunks sent, then its connection lost before the chunk that ends it:
    the body is cut after the head."""
    if reply.cut != LOST:
        raise AssertionError(f"a body the fake cannot end: {reply.cut}")
    response = web.StreamResponse(status=reply.status, headers=reply.headers)
    response.enable_chunked_encoding()
    await response.prepare(request)
    for chunk in reply.chunks or []:
        await response.write(read_bytes(chunk))
    # What was written is in the system's hands before the connection is
    # dropped: dropping it discards only what the transport still holds.
    if request.transport.get_write_buffer_size():
        raise AssertionError("the cut body is not sent whole")
    request.transport.abort()
    return response


def response_of(reply: Reply) -> web.Response:
    """The answer the fake gives for ``reply``: its headers as written, the
    content type ``application/json`` exactly, as discord.py reads JSON
    only of that type."""
    if reply.text is not None:
        body = reply.text.encode("utf-8")
    elif reply.body is not None:
        body = json.dumps(reply.body).encode("utf-8")
    else:
        body = b""
    return web.Response(status=reply.status, headers=reply.headers, body=body)


# -- The waits discord.py takes ------------------------------------------------------------


class Waits:
    """The ``asyncio`` module as ``discord.http`` reads it, its ``sleep``
    recording the wait on the last exchange of the case the fake serves and
    taking none. A wait of 0 s, the refresh of a bucket an answer without
    rate-limit headers leaves at 0, is no wait and is not written."""

    def __init__(self, fake: Fake) -> None:
        self._fake = fake

    def __getattr__(self, name: str) -> Any:
        return getattr(asyncio, name)

    def sleep(self, delay: float, result: Any = None) -> Any:
        caller = sys._getframe(1).f_code.co_name
        if delay:
            session = self._fake.current()
            if not session.exchanges:
                raise AssertionError(f"{session.name}: a wait of {delay} s before any exchange")
            exchange = session.exchanges[-1]
            exchange["wait"] = {"seconds": float(delay), "from": wait_source(caller, exchange)}
        return asyncio.sleep(0, result)


def wait_source(caller: str, exchange: dict[str, Any]) -> str:
    """Where discord.py took a wait from: the rate-limit headers of the
    answer (a bucket's refresh), its ``retry_after`` (a 429), or its own
    backoff of 1 + 2 × the tries already made (a 5xx)."""
    if caller == "_refresh":
        return "the answer's headers"
    status = exchange["response"].get("status")
    if caller == "request" and status == 429:
        return "the answer's body"
    if caller == "request" and status is not None and status >= 500:
        return "the SDK's backoff"
    raise AssertionError(f"a wait from {caller} after {exchange['response']}")
