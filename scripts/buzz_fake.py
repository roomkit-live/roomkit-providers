"""A fake Buzz relay on the loopback, for the capture of RoomKit's Python Buzz
provider and relay source (``generate_buzz_cases.py``): one port of
127.0.0.1 serving both what buzzkit's client reaches from a relay URL, the
HTTP bridge (``POST /events``, its ``http://`` form) and the relay's
WebSocket (its ``ws://`` form, at whatever path the URL names).

The bridge answers each ``POST`` with the case's next reply
(``wire_capture.Reply``), or fails as the reply says: it holds its answer
until the case releases it (a timeout), drops the connection (``LOST``) or
resets it (``RESET``).

The WebSocket follows a script per connection (``Attempt``): it refuses the
upgrade (a status, and a ``Location`` where the script gives one), or
redirects it, or accepts it and sends NIP-42's ``["AUTH", <challenge>]``; it
answers the client's ``["AUTH", event]`` with ``["OK", id, accepted,
message]``, or not at all, or closes the socket with a code; it answers each
``["EVENT", event]`` the client publishes (a join, kind 9000; a presence,
20001; a leave, 9022) with OK, accepted unless the script says otherwise;
it answers ``["REQ", sub, filter]`` with the script's stored events, then
``["EOSE", sub]``; it records ``CLOSE``. The generator then sends the
script's live events, and the ending: ``["CLOSED", sub, reason]``, a close
with a code, a dropped connection, or nothing (the generator stops the
source). Every frame either side sent is recorded, in order, as the fake
saw it, with the ``Host`` the client named and the path it asked for, and
the ``Authorization`` it sent where it sent one.

The relay listens on two more ports, whatever connection comes there taking
the case's next attempt alike: another (``other_port``), where a redirect
may send the client, and one over TLS (``tls_port``), with the certificate
the run's authority signed (``buzz_reach.Authority``).

The fake is written on asyncio's streams and websockets' sans-I/O server
(``websockets.server.ServerProtocol``): no other server library is needed
beside what ``roomkit[buzz]`` installs.
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import hashlib
import http
import json
import socket
import ssl
import struct
import time
import uuid
from dataclasses import dataclass, field
from typing import Any

from buzz_events import event_id, verifies
from websockets.exceptions import ProtocolError
from websockets.frames import Close, Frame, Opcode
from websockets.http11 import Request
from websockets.server import ServerProtocol
from wire_capture import LOST, RESET, Reply

# The challenge the relay sends a connection: its number in the case.
CHALLENGE = "roomkit-capture-challenge-{}"

# What the fake writes in its answer where the posted event's id goes, and
# writes there in place of the id when the answer is sent.
POSTED = "<posted id>"

# The kinds of the events a client publishes on the WebSocket.
JOIN = 9000
PRESENCE = 20001
LEAVE = 9022


@dataclass(frozen=True)
class Answer:
    """What the relay answers an event a client publishes, or its AUTH:
    accepted or not, the OK's message, or no answer at all; in place of an
    event's OK, ``closes``, the code it closes the socket with,
    ``resets``, the connection reset (no close, no FIN), or ``writes``, the
    bytes written on the connection as they are, whatever frame they make."""

    accepted: bool = True
    message: str = ""
    silent: bool = False
    closes: int | None = None
    resets: bool = False
    writes: bytes | None = None

    def written(self) -> dict[str, Any]:
        if self.silent:
            return {"answered": False}
        if self.closes is not None:
            return {"closes": self.closes}
        if self.resets:
            return {"resets": True}
        if self.writes is not None:
            return {"writes": self.writes.hex()}
        return {"accepted": self.accepted, "message": self.message}


ACCEPTED = Answer()
SILENT = Answer(silent=True)


def rejected(message: str) -> Answer:
    return Answer(accepted=False, message=message)


def closing(code: int) -> Answer:
    return Answer(closes=code)


RESETS = Answer(resets=True)


def writing(frame: bytes) -> Answer:
    return Answer(writes=frame)


# The NOTICE a frame of a given size is made of: its text padded.
NOTICE_HEAD = '["NOTICE","'
NOTICE_TAIL = '"]'


@dataclass(frozen=True)
class Raw:
    """A frame the relay sends as it is written, whatever it reads as:
    ``text``, or, where ``size`` is given, a NOTICE of that many bytes."""

    text: str = ""
    size: int = 0

    @property
    def sent(self) -> str:
        if not self.size:
            return self.text
        padding = self.size - len(NOTICE_HEAD) - len(NOTICE_TAIL)
        return NOTICE_HEAD + "x" * padding + NOTICE_TAIL

    def written(self) -> dict[str, Any]:
        return {"size": self.size} if self.size else {"text": self.text}


@dataclass(frozen=True)
class Attempt:
    """What the fake relay does with one WebSocket connection of a case.

    ``refused``: nothing listens (the case's relay URL names a closed
    port). ``unreached``: the connection never reaches the relay, failed by
    what stands before it (a proxy). ``upgrade``: the HTTP status the
    upgrade is refused with, and ``location`` the ``Location`` it names,
    which the client is not to follow (a redirect it refuses, or the last of
    too many). ``redirect``: the status and the ``Location`` of a redirect
    the client follows: its next connection is the case's next attempt,
    with no backoff between. A location names the fake's ports by their
    placeholders (``<port>``, ``<other port>``, ``<tls port>``).
    ``challenge``: whether the relay sends NIP-42's challenge;
    ``at_challenge``, a ``Raw`` frame sent in place of it. ``auth``: how
    it answers the AUTH; ``close_at_auth``: the code it closes the socket
    with instead. ``answers``: how it answers an event of each kind the
    client publishes, accepted by default, or the code it closes the socket
    with, or the reset of the connection, or bytes written as they are, in
    place of the answer. ``stored``: the events it sends
    after REQ, before EOSE. ``live``: the events the generator sends once
    the session is settled, one at a time. ``beats``: the presence
    heartbeats the generator lets the source take. ``ending``: what ends
    the connection: ``("closed", reason)``, a ``CLOSED`` of the
    subscription; ``("close", code)``, a close frame with ``code``;
    ``("lost", None)``, the TCP connection dropped; ``None``, the source
    stops. ``lasts``: the seconds the source's monotonic clock reads the
    connection as lasting, passed as its ending is played. A live item may
    be a ``Raw`` frame, sent as it is written; ``at_auth``, a ``Raw`` frame
    sent in place of the AUTH's OK."""

    refused: bool = False
    unreached: bool = False
    upgrade: int | None = None
    location: str | None = None
    redirect: tuple[int, str] | None = None
    challenge: bool = True
    at_challenge: Raw | None = None
    auth: Answer = ACCEPTED
    close_at_auth: int | None = None
    at_auth: Raw | None = None
    answers: tuple[tuple[int, Answer], ...] = ()
    stored: tuple[dict[str, Any], ...] = ()
    live: tuple[dict[str, Any] | Raw, ...] = ()
    beats: int = 0
    ending: tuple[str, Any] | None = None
    lasts: float = 0.0

    def answer_to(self, kind: int) -> Answer:
        return dict(self.answers).get(kind, ACCEPTED)

    @property
    def reaches(self) -> bool:
        """Whether the connection reaches the relay."""
        return not (self.refused or self.unreached)

    @property
    def answer(self) -> tuple[int, str | None] | None:
        """The status and the location the upgrade is answered with in
        place of its acceptance, if it is."""
        if self.redirect is not None:
            return self.redirect
        if self.upgrade is not None:
            return (self.upgrade, self.location)
        return None

    @property
    def silent(self) -> bool:
        """Whether the relay leaves a frame of the client unanswered."""
        unanswered = not self.challenge or self.auth.silent or self.at_auth is not None
        unanswered = unanswered or self.at_challenge is not None
        return unanswered or any(a.silent for _, a in self.answers)

    def written(self) -> dict[str, Any]:
        """The attempt as the fixture writes it: what is not the default."""
        written: dict[str, Any] = {}
        if self.refused:
            return {"refused": True}
        if self.unreached:
            return {"unreached": True}
        if self.upgrade is not None:
            if self.location is not None:
                return {"upgrade_refused": self.upgrade, "location": self.location}
            return {"upgrade_refused": self.upgrade}
        if self.redirect is not None:
            return {"redirect": {"status": self.redirect[0], "location": self.redirect[1]}}
        if not self.challenge:
            written["challenge"] = False
        elif self.at_challenge is not None:
            written["at_challenge"] = self.at_challenge.written()
        if self.close_at_auth is not None:
            written["close_at_auth"] = self.close_at_auth
        elif self.at_auth is not None:
            written["at_auth"] = self.at_auth.written()
        elif self.auth != ACCEPTED:
            written["auth"] = self.auth.written()
        if self.answers:
            written["answers"] = {str(kind): a.written() for kind, a in self.answers}
        if self.stored:
            written["stored"] = list(self.stored)
        if self.live:
            written["live"] = [
                {"raw": item.written()} if isinstance(item, Raw) else item for item in self.live
            ]
        if self.beats:
            written["beats"] = self.beats
        if self.ending is not None:
            written["ending"] = {"by": self.ending[0], "with": self.ending[1]}
        if self.lasts:
            written["lasts"] = self.lasts
        return written


@dataclass
class Connection:
    """One WebSocket connection the fake took, and what it recorded of it."""

    number: int
    attempt: Attempt
    host: str
    path: str
    authorization: str | None = None
    # The extensions the upgrade offered (Sec-WebSocket-Extensions), none
    # of which the fake agrees to.
    extensions: str | None = None
    frames: list[dict[str, Any]] = field(default_factory=list)
    subscription: str | None = None
    # How many presence events the relay answered; how many REQ it took.
    presences: int = 0
    requests: int = 0
    ended: bool = False
    protocol: ServerProtocol | None = None
    writer: asyncio.StreamWriter | None = None

    def send(self, frame: list[Any]) -> list[Any]:
        """Send ``frame`` as text and record it."""
        if self.protocol is None or self.writer is None:
            raise AssertionError("no WebSocket to send on")
        self.protocol.send_text(json.dumps(frame).encode("utf-8"))
        self.frames.append({"relay": frame})
        self.flush()
        return frame

    def send_raw(self, raw: Raw) -> None:
        """Send ``raw`` as it is written, and record it."""
        if self.protocol is None or self.writer is None:
            raise AssertionError("no WebSocket to send on")
        self.protocol.send_text(raw.sent.encode("utf-8"))
        self.frames.append({"relay sends": raw.written()})
        self.flush()

    def close(self, code: int) -> None:
        """Start the closing handshake with ``code``: a code websockets
        will not send (999) is written as it is."""
        if self.protocol is None or self.writer is None:
            raise AssertionError("no WebSocket to close")
        try:
            self.protocol.send_close(code)
        except ProtocolError:
            self.writer.write(bytes([0x88, 2]) + struct.pack("!H", code))
        self.frames.append({"relay closes": {"code": code, "reason": ""}})
        self.flush()

    def write(self, data: bytes) -> None:
        """Write ``data`` as it is, whatever frame it makes, and record it."""
        if self.writer is None:
            raise AssertionError("no connection to write on")
        self.frames.append({"relay writes": data.hex()})
        self.writer.write(data)

    def drop(self) -> None:
        """Drop the TCP connection with no closing handshake."""
        if self.writer is None:
            raise AssertionError("no connection to drop")
        self.frames.append({"relay drops the connection": True})
        self.writer.transport.abort()

    def reset(self) -> None:
        """Reset the TCP connection: closed with no linger, the client
        reads a reset."""
        if self.writer is None:
            raise AssertionError("no connection to reset")
        self.frames.append({"relay resets the connection": True})
        held = self.writer.transport.get_extra_info("socket")
        held.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        self.writer.transport.abort()

    def flush(self) -> None:
        if self.protocol is None or self.writer is None:
            return
        for data in self.protocol.data_to_send():
            if data:
                self.writer.write(data)
            elif self.writer.can_write_eof():
                self.writer.write_eof()

    def written(self) -> dict[str, Any]:
        written: dict[str, Any] = {"host": self.host, "path": self.path}
        if self.authorization is not None:
            written["authorization"] = self.authorization
        if self.extensions is not None:
            written["extensions"] = self.extensions
        return {**written, "frames": self.frames}


@dataclass
class Script:
    """What the fake serves one case and records of it: the bridge's
    replies, in order, and a WebSocket attempt per connection, in order."""

    name: str
    replies: tuple[Reply, ...] = ()
    attempts: tuple[Attempt, ...] = ()
    exchanges: list[dict[str, Any]] = field(default_factory=list)
    connections: list[Connection] = field(default_factory=list)
    unexpected: list[str] = field(default_factory=list)
    # What a reply that holds its answer back waits for.
    released: asyncio.Event = field(default_factory=asyncio.Event)
    # The ids of the events the bridge was asked to post, in order.
    posted: list[str] = field(default_factory=list)

    @property
    def silent(self) -> bool:
        return any(attempt.silent for attempt in self.attempts)

    def all_asked_for(self) -> None:
        if self.unexpected:
            raise AssertionError(f"{self.name}: {self.unexpected}")
        if len(self.exchanges) != len(self.replies):
            raise AssertionError(f"{self.name}: {len(self.replies)} replies, not all asked for")
        reached = [attempt for attempt in self.attempts if attempt.reaches]
        if len(self.connections) != len(reached):
            raise AssertionError(
                f"{self.name}: {len(reached)} connections scripted, {len(self.connections)} made"
            )


@dataclass
class Received:
    """An HTTP request the bridge read."""

    method: str
    target: str
    headers: dict[str, str]
    body: bytes


class Fake:
    """The relay's HTTP bridge and WebSocket, on 127.0.0.1, one case at a
    time: on its port, on another, and over TLS where it is given the TLS
    of a server."""

    def __init__(self, window: Window) -> None:
        self.script: Script | None = None
        self.port = 0
        self.other_port = 0
        self.tls_port = 0
        self.window = window
        self._servers: list[asyncio.Server] = []

    async def start(self, tls: ssl.SSLContext | None = None) -> None:
        main = await asyncio.start_server(self._accepted, "127.0.0.1", 0)
        other = await asyncio.start_server(self._accepted, "127.0.0.1", 0)
        self._servers = [main, other]
        self.port = main.sockets[0].getsockname()[1]
        self.other_port = other.sockets[0].getsockname()[1]
        if tls is not None:
            secure = await asyncio.start_server(self._accepted, "127.0.0.1", 0, ssl=tls)
            self._servers.append(secure)
            self.tls_port = secure.sockets[0].getsockname()[1]

    async def close(self) -> None:
        """Stop listening, and drop the connections still open: a case that
        failed may leave one."""
        for server in self._servers:
            server.close()
        for connection in self.script.connections if self.script is not None else []:
            if connection.writer is not None:
                connection.writer.transport.abort()
        for server in self._servers:
            await server.wait_closed()

    def located(self, location: str) -> str:
        """``location`` with the fake's ports in place of their
        placeholders."""
        for placeholder, port in (
            ("<port>", self.port),
            ("<other port>", self.other_port),
            ("<tls port>", self.tls_port),
        ):
            location = location.replace(placeholder, str(port))
        return location

    @property
    def relay_url(self) -> str:
        return f"ws://127.0.0.1:{self.port}"

    def serve(self, script: Script) -> Script:
        self.script = script
        return script

    def current(self) -> Script:
        if self.script is None:
            raise AssertionError("a connection with no case served")
        return self.script

    async def _accepted(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            head = await reader.readuntil(b"\r\n\r\n")
        except (asyncio.IncompleteReadError, ConnectionError, ssl.SSLError):
            writer.close()
            return
        method, target, headers = parsed_head(head)
        script = self.current()
        if headers.get("upgrade", "").lower() == "websocket":
            await self._relay(script, head, target, reader, writer)
        elif method == "POST":
            body = await reader.readexactly(int(headers.get("content-length", "0")))
            await self._bridge(script, Received(method, target, headers, body), writer)
        else:
            script.unexpected.append(f"{method} {target}: a request the relay does not serve")
            writer.close()

    # -- The HTTP bridge --

    async def _bridge(
        self, script: Script, received: Received, writer: asyncio.StreamWriter
    ) -> None:
        at = len(script.exchanges)
        if received.target.rpartition("/")[2] != "events" or at >= len(script.replies):
            script.unexpected.append(f"POST {received.target}: a request the case does not answer")
            writer.close()
            return
        reply = script.replies[at]
        posted = json.loads(received.body).get("id")
        script.posted.append(posted)
        url = f"http://127.0.0.1:{self.port}{received.target}"
        written = written_request(
            received.method, url, received.headers, received.body, self.window
        )
        script.exchanges.append({"request": written, "response": answered_reply(reply)})
        if reply.failure == "timeout":
            await script.released.wait()
        if reply.failure == LOST:
            writer.transport.abort()
            return
        if reply.failure == RESET:
            held = writer.transport.get_extra_info("socket")
            held.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
            writer.transport.abort()
            return
        if reply.failure is not None:
            writer.close()
            return
        writer.write(response_bytes(reply, posted))
        with contextlib.suppress(ConnectionError):
            await writer.drain()
        writer.close()

    # -- The relay's WebSocket --

    async def _relay(
        self,
        script: Script,
        head: bytes,
        target: str,
        reader: asyncio.StreamReader,
        writer: asyncio.StreamWriter,
    ) -> None:
        reached = [attempt for attempt in script.attempts if attempt.reaches]
        number = len(script.connections)
        if number >= len(reached):
            script.unexpected.append(f"connection {number + 1}: more than the case scripts")
            writer.close()
            return
        attempt = reached[number]
        protocol = ServerProtocol()
        protocol.receive_data(head)
        [request] = [event for event in protocol.events_received() if isinstance(event, Request)]
        host = request.headers.get("Host", "")
        connection = Connection(
            number,
            attempt,
            host,
            request.path,
            authorization=request.headers.get("Authorization"),
            extensions=request.headers.get("Sec-WebSocket-Extensions"),
            protocol=protocol,
            writer=writer,
        )
        answer = attempt.answer
        if answer is None:
            protocol.send_response(protocol.accept(request))
        elif answer[1] is None:
            protocol.send_response(protocol.reject(answer[0], "Refused by the case.\n"))
            connection.frames.append({"relay refuses the upgrade": answer[0]})
        else:
            response = protocol.reject(answer[0], "")
            response.headers["Location"] = self.located(answer[1])
            protocol.send_response(response)
            answered = {"status": answer[0], "location": answer[1]}
            connection.frames.append({"relay answers the upgrade": answered})
        connection.flush()
        script.connections.append(connection)
        if answer is None:
            if attempt.at_challenge is not None:
                connection.send_raw(attempt.at_challenge)
            elif attempt.challenge:
                connection.send(["AUTH", CHALLENGE.format(number + 1)])
            await self._frames(connection, reader)
        writer.close()
        connection.ended = True

    async def _frames(self, connection: Connection, reader: asyncio.StreamReader) -> None:
        protocol = connection.protocol
        if protocol is None:
            raise AssertionError("no protocol")
        while True:
            try:
                data = await reader.read(65536)
            except ConnectionError:
                data = b""
            if data:
                protocol.receive_data(data)
            else:
                protocol.receive_eof()
            for event in protocol.events_received():
                if isinstance(event, Frame):
                    self._frame(connection, event)
            connection.flush()
            if not data or protocol.close_expected() and protocol.close_rcvd is not None:
                return

    def _frame(self, connection: Connection, frame: Frame) -> None:
        if frame.opcode is Opcode.CLOSE:
            close = Close.parse(frame.data)
            connection.frames.append(
                {"client closes": {"code": close.code, "reason": close.reason}}
            )
            return
        if frame.opcode is not Opcode.TEXT:
            return
        message = json.loads(frame.data)
        connection.frames.append({"client": message})
        kind = message[0]
        if kind == "AUTH":
            self._authenticated(connection, message[1])
        elif kind == "EVENT":
            event = message[1]
            answer = connection.attempt.answer_to(event["kind"])
            if answer.resets:
                connection.reset()
                return
            if answer.closes is not None:
                connection.close(answer.closes)
            elif answer.writes is not None:
                connection.write(answer.writes)
            elif not answer.silent:
                connection.send(["OK", event["id"], answer.accepted, answer.message])
            if event["kind"] == PRESENCE:
                connection.presences += 1
        elif kind == "REQ":
            connection.subscription = message[1]
            for stored in connection.attempt.stored:
                connection.send(["EVENT", message[1], stored])
            connection.send(["EOSE", message[1]])
            connection.requests += 1
        elif kind != "CLOSE":
            self.current().unexpected.append(f"a client frame {kind}")

    def _authenticated(self, connection: Connection, event: dict[str, Any]) -> None:
        attempt = connection.attempt
        if attempt.close_at_auth is not None:
            connection.close(attempt.close_at_auth)
            return
        if attempt.at_auth is not None:
            connection.send_raw(attempt.at_auth)
            return
        if not attempt.auth.silent:
            connection.send(["OK", event["id"], attempt.auth.accepted, attempt.auth.message])


# -- How what a client made is written ----------------------------------------------------

# What stands for the parts of an event a client signs that differ at each
# run: its id, its signature, its clock.
ID = "<id>"
SIG = "<sig>"
CREATED_AT = "<now>"
# What stands for NIP-98's nonce, and for its hash of the body.
NONCE = "<nonce>"
PAYLOAD = "<body sha256>"
# What stands, in a relay's OK, for the id of the client's event it answers.
ANSWERED = "<answered id>"

# The headers of a bridge request the fixture keeps: NIP-98's, the body's
# type, and what httpx sends by default.
KEPT_HEADERS = ("authorization", "content-type", "accept", "user-agent")

EVENT_FIELDS = ["id", "pubkey", "created_at", "kind", "tags", "content", "sig"]


class Window:
    """The instants a run lasts, in seconds of the machine's clock: what a
    client's ``created_at`` must lie within."""

    def __init__(self) -> None:
        self.start = int(time.time())

    def holds(self, instant: Any) -> bool:
        return isinstance(instant, int) and self.start <= instant <= int(time.time())


def written_event(event: dict[str, Any], window: Window) -> dict[str, Any]:
    """An event a client signed, as the fixture writes it: its id, its
    signature and its ``created_at`` as placeholders, once checked (the id
    is NIP-01's hash of its fields, buzzkit verifies the signature, the
    instant lies within the run)."""
    if list(event) != EVENT_FIELDS:
        raise AssertionError(f"an event of other fields: {list(event)}")
    if event_id(event) != event["id"] or not verifies(event):
        raise AssertionError(f"an event that does not verify: {event}")
    if not window.holds(event["created_at"]):
        raise AssertionError(f"an event of another time: {event['created_at']}")
    return {**event, "id": ID, "created_at": CREATED_AT, "sig": SIG}


def written_authorization(
    value: str | None, method: str, url: str, body: bytes, window: Window
) -> Any:
    """NIP-98's ``Authorization: Nostr <base64 event>``, the event decoded
    and written as ``written_event`` writes one, its nonce and its hash of
    the body as placeholders once checked (a UUID, the SHA-256 of
    ``body``), and its ``u`` and ``method`` tags checked against the
    request."""
    if value is None:
        return None
    scheme, _, encoded = value.partition(" ")
    event = json.loads(base64.b64decode(encoded, validate=True))
    tags = []
    for tag in event["tags"]:
        name, given = tag[0], tag[1]
        if name == "u" and given != url:
            raise AssertionError(f"NIP-98 names {given}, not {url}")
        if name == "method" and given != method:
            raise AssertionError(f"NIP-98 names {given}, not {method}")
        if name == "nonce":
            uuid.UUID(given)
            tag = [name, NONCE]
        if name == "payload":
            if given != hashlib.sha256(body).hexdigest():
                raise AssertionError("NIP-98's payload is not the hash of the body")
            tag = [name, PAYLOAD]
        tags.append(tag)
    return {"scheme": scheme, "event": {**written_event(event, window), "tags": tags}}


def written_request(
    method: str, url: str, headers: Any, body: bytes, window: Window
) -> dict[str, Any]:
    """A request to the bridge as the fixture writes it: its method, its
    whole URL, the headers ``KEPT_HEADERS`` names (null where not sent),
    NIP-98's event decoded, and the event its body holds."""
    kept: dict[str, Any] = {name: headers.get(name) for name in KEPT_HEADERS}
    kept["authorization"] = written_authorization(kept["authorization"], method, url, body, window)
    return {
        "method": method,
        "url": url,
        "headers": kept,
        "body": written_event(json.loads(body), window),
    }


def written_frames(frames: list[dict[str, Any]], window: Window) -> list[dict[str, Any]]:
    """A connection's frames as the fixture writes them: each event the
    client signed as ``written_event`` writes it, and, in a relay's OK, the
    id of the client's event it answers ``ANSWERED``."""
    made: set[str] = set()
    written = []
    for frame in frames:
        sent = frame.get("client")
        if isinstance(sent, list) and sent[0] in ("AUTH", "EVENT"):
            made.add(sent[1]["id"])
            frame = {"client": [sent[0], written_event(sent[1], window), *sent[2:]]}
        answer = frame.get("relay")
        if isinstance(answer, list) and answer[0] == "OK":
            if answer[1] not in made:
                raise AssertionError(f"an OK of an event the client did not send: {answer}")
            frame = {"relay": ["OK", ANSWERED, *answer[2:]]}
        written.append(frame)
    return written


def without_ports(value: Any, ports: dict[int, str]) -> Any:
    """``value`` with each port of ``ports`` written as its placeholder where
    its texts name an address of the loopback."""
    if isinstance(value, str):
        for port, placeholder in ports.items():
            for form in ("127.0.0.1:{}", "('127.0.0.1', {})"):
                value = value.replace(form.format(port), form.format(placeholder))
        return value
    if isinstance(value, dict):
        return {key: without_ports(item, ports) for key, item in value.items()}
    if isinstance(value, list):
        return [without_ports(item, ports) for item in value]
    return value


def named(value: Any, texts: dict[str, str]) -> Any:
    """``value`` with each key of ``texts`` written as its value, wherever
    a text holds it."""
    if isinstance(value, str):
        for text, name in texts.items():
            value = value.replace(text, name)
        return value
    if isinstance(value, dict):
        return {key: named(item, texts) for key, item in value.items()}
    if isinstance(value, list):
        return [named(item, texts) for item in value]
    return value


def parsed_head(head: bytes) -> tuple[str, str, dict[str, str]]:
    """The method, the target and the headers (their names in lower case)
    of an HTTP request's head."""
    lines = head.decode("latin-1").split("\r\n")
    method, target, _ = lines[0].split(" ", 2)
    headers = {}
    for line in lines[1:]:
        if line:
            name, _, value = line.partition(":")
            headers[name.strip().lower()] = value.strip()
    return method, target, headers


def answered_reply(reply: Reply) -> dict[str, Any]:
    """The bridge's answer as the fixture writes it."""
    if reply.failure is not None:
        return {"failure": reply.failure}
    written: dict[str, Any] = {"status": reply.status, "headers": reply.headers}
    if reply.text is not None:
        return {**written, "text": reply.text}
    return {**written, "json": reply.body}


def response_bytes(reply: Reply, posted: str | None) -> bytes:
    """The answer ``reply`` sends, the posted event's id in place of
    ``POSTED``."""
    if reply.text is not None:
        body = reply.text.encode("utf-8")
    else:
        body = json.dumps(reply.body).replace(f'"{POSTED}"', json.dumps(posted)).encode("utf-8")
    phrase = http.HTTPStatus(reply.status).phrase
    head = [f"HTTP/1.1 {reply.status} {phrase}"]
    head += [f"{name}: {value}" for name, value in reply.headers.items()]
    head += [f"content-length: {len(body)}", "connection: close"]
    return ("\r\n".join(head) + "\r\n\r\n").encode("latin-1") + body
