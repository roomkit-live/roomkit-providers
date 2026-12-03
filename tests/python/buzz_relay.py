"""A local fake of a Buzz relay for the Python tests: its WebSocket served
as Python's capture served it, as the Rust harness's ``RelayFake`` serves
it (``harness::buzz`` of ``crates/roomkit-providers-client``).

Each connection the source makes is answered as the case's next attempt
says, and every frame is recorded in the order the fake saw it, with the
``Host`` and the path the upgrade named. The fake listens on its port, on
another (where a redirect may send the source) and, given the TLS of a
server, on a third over TLS: whatever connection comes takes the next
attempt. An attempt may refuse the upgrade, with a ``Location`` or not, or
redirect it; one ``refused`` has nothing listen on the port, one
``unreached`` takes no connection: what stands before the relay fails it.

The fake sends AUTH first (``roomkit-capture-challenge-<n>``, the n-th
connection), answers each event with an OK (the case's ``answers`` by kind,
accepted by default), and answers REQ with the stored events and EOSE at
once. The session is settled once the source waits for its next heartbeat
(where it announces its presence) and handled what it received: then the
live events are sent one at a time, each once the one before was handled,
then the attempt's ending.

The source's waits are the native replay's (``_ReplayScript``), which the
fake drives as the harness's script: the connection it is ready for, the
heartbeats a connection lets through, the answers it does not give.

``LiveRelay`` serves the tests of a source's life instead: it answers
whatever comes, on as many connections as come, and records each.

The Nostr events the client signed are checked here, as the fixture
checked Python's (BIP-340, in integers), and written ``<id>``, ``<sig>``
and ``<now>`` once they check. The WebSocket protocol is written on
asyncio's streams (``discord_gateway._Socket``): the tests install no
WebSocket library.
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import copy
import hashlib
import json
import socket
import ssl
import struct
import time
from collections.abc import Awaitable, Callable
from dataclasses import dataclass
from http import HTTPStatus
from typing import Any

from discord_gateway import ACCEPT_KEY, CLOSE, PING, PONG, TEXT, _Socket

# The subscription buzzkit opens.
SUBSCRIPTION = "sub"
# The kind of the agent's presence.
KIND_PRESENCE = 20001
# What the fixture writes in place of what no replay draws again.
ID, SIG, NOW = "<id>", "<sig>", "<now>"


# -- BIP-340's check of a Nostr event ---------------------------------------------------

_P = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEFFFFFC2F
_N = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141
_G = (
    0x79BE667EF9DCBBAC55A06295CE870B07029BFCDB2DCE28D959F2815B16F81798,
    0x483ADA7726A3C4655DA4FBFC0E1108A8FD17B448A68554199C47D08FFB10D4B8,
    1,
)
_INFINITY = (0, 1, 0)

Jacobian = tuple[int, int, int]


def _double(point: Jacobian) -> Jacobian:
    x, y, z = point
    if z == 0 or y == 0:
        return _INFINITY
    y2 = y * y % _P
    s = 4 * x * y2 % _P
    m = 3 * x * x % _P
    x3 = (m * m - 2 * s) % _P
    return x3, (m * (s - x3) - 8 * y2 * y2) % _P, 2 * y * z % _P


def _add(first: Jacobian, second: Jacobian) -> Jacobian:
    if first[2] == 0:
        return second
    if second[2] == 0:
        return first
    x1, y1, z1 = first
    x2, y2, z2 = second
    z1z1, z2z2 = z1 * z1 % _P, z2 * z2 % _P
    u1, u2 = x1 * z2z2 % _P, x2 * z1z1 % _P
    s1, s2 = y1 * z2 * z2z2 % _P, y2 * z1 * z1z1 % _P
    if u1 == u2:
        return _double(first) if s1 == s2 else _INFINITY
    h, r = (u2 - u1) % _P, (s2 - s1) % _P
    h2 = h * h % _P
    h3 = h * h2 % _P
    u1h2 = u1 * h2 % _P
    x3 = (r * r - h3 - 2 * u1h2) % _P
    return x3, (r * (u1h2 - x3) - s1 * h3) % _P, h * z1 * z2 % _P


def _times(point: Jacobian, scalar: int) -> Jacobian:
    result = _INFINITY
    for bit in bin(scalar)[2:]:
        result = _double(result)
        if bit == "1":
            result = _add(result, point)
    return result


def _affine(point: Jacobian) -> tuple[int, int] | None:
    x, y, z = point
    if z == 0:
        return None
    inverse = pow(z, _P - 2, _P)
    inverse2 = inverse * inverse % _P
    return x * inverse2 % _P, y * inverse2 * inverse % _P


def _tagged(tag: str, data: bytes) -> bytes:
    hashed = hashlib.sha256(tag.encode()).digest()
    return hashlib.sha256(hashed + hashed + data).digest()


def _schnorr_verifies(message: bytes, key: bytes, signature: bytes) -> bool:
    """BIP-340's verification of `signature` of `message` by `key`."""
    x = int.from_bytes(key, "big")
    if x >= _P:
        return False
    y = pow((pow(x, 3, _P) + 7) % _P, (_P + 1) // 4, _P)
    if (y * y - pow(x, 3, _P) - 7) % _P:
        return False
    point = (x, y if y % 2 == 0 else _P - y, 1)
    r, s = int.from_bytes(signature[:32], "big"), int.from_bytes(signature[32:], "big")
    if r >= _P or s >= _N:
        return False
    challenge = _tagged("BIP0340/challenge", signature[:32] + key + message)
    e = int.from_bytes(challenge, "big") % _N
    found = _affine(_add(_times(_G, s), _times(point, _N - e)))
    return found is not None and found[1] % 2 == 0 and found[0] == r


def event_id(event: dict[str, Any]) -> str:
    """NIP-01's id of `event`: the SHA-256 of its serialized fields."""
    fields = [0, event["pubkey"], event["created_at"], event["kind"], event["tags"]]
    serialized = json.dumps([*fields, event["content"]], separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(serialized.encode()).hexdigest()


def verifies(event: Any) -> bool:
    """Whether `event` is a Nostr event whose id is the hash of its fields
    and whose signature its author made."""
    try:
        if event_id(event) != event["id"]:
            return False
        message = bytes.fromhex(event["id"])
        key, signature = bytes.fromhex(event["pubkey"]), bytes.fromhex(event["sig"])
    except (KeyError, TypeError, ValueError):
        return False
    if len(message) != 32 or len(key) != 32 or len(signature) != 64:
        return False
    return _schnorr_verifies(message, key, signature)


def signed_written(event: Any, within: range) -> bool:
    """Writes ``<id>``, ``<sig>`` and ``<now>`` into `event` in place of its
    id, signature and time, where it verifies and its time lies `within`
    the replay: whether it did."""
    if not isinstance(event, dict):
        return False
    created_at = event.get("created_at")
    timely = isinstance(created_at, int) and created_at in within
    if not timely or not verifies(event):
        return False
    event.update({"id": ID, "sig": SIG, "created_at": NOW})
    return True


def now() -> int:
    return int(time.time())


# -- The fakes' ports --------------------------------------------------------------------


@dataclass
class Ports:
    """The ports of a case's fakes: the relay's, its other port (where a
    redirect may send the source) and its port over TLS; the proxy's, plain
    and over TLS; and one nothing listens on."""

    relay: int = 0
    other: int = 0
    tls: int = 0
    proxy: int = 0
    proxy_tls: int = 0
    closed: int = 0

    def placeholders(self) -> list[tuple[int, str]]:
        """Each port the case has, with its placeholder: the relay's last,
        so that where the relay's URL names the closed port, ``<port>``
        stands for it."""
        every = [
            (self.other, "<other port>"),
            (self.tls, "<tls port>"),
            (self.proxy, "<proxy port>"),
            (self.proxy_tls, "<proxy tls port>"),
            (self.closed, "<closed port>"),
            (self.relay, "<port>"),
        ]
        return [(port, placeholder) for port, placeholder in every if port]

    def written(self, text: str) -> str:
        """`text` with each port written as its placeholder where it names
        an address of the loopback, as an address or as Python writes one."""
        chosen: list[tuple[int, str]] = []
        for port, placeholder in reversed(self.placeholders()):
            if all(taken != port for taken, _ in chosen):
                chosen.append((port, placeholder))
        for port, placeholder in chosen:
            text = text.replace(f"127.0.0.1:{port}", f"127.0.0.1:{placeholder}")
            text = text.replace(f"('127.0.0.1', {port})", f"('127.0.0.1', {placeholder})")
        return text

    def placed(self, text: str) -> str:
        """`text` with each placeholder written as its port."""
        for port, placeholder in self.placeholders():
            text = text.replace(placeholder, str(port))
        return text


# -- The fake relay ----------------------------------------------------------------------


def _answer_of(attempt: dict[str, Any]) -> tuple[int, str | None] | None:
    """The status and the location `attempt` answers the upgrade with in
    place of its acceptance, if it answers one: a redirect, or a refusal."""
    if "redirect" in attempt and attempt["redirect"] is not None:
        redirect = attempt["redirect"]
        status, location = redirect.get("status"), redirect.get("location")
    elif attempt.get("upgrade_refused") is not None:
        status, location = attempt["upgrade_refused"], attempt.get("location")
    else:
        return None
    if not isinstance(status, int):
        return None
    return status, location if isinstance(location, str) else None


def _answered_frame(answer: tuple[int, str | None] | None) -> dict[str, Any]:
    """What the fixture records of an upgrade answered otherwise than
    accepted."""
    if answer is None:
        return {"relay refuses the upgrade": None}
    status, location = answer
    if location is None:
        return {"relay refuses the upgrade": status}
    return {"relay answers the upgrade": {"status": status, "location": location}}


def _notice_of(size: int) -> str:
    """The NOTICE of `size` bytes, its text padded: Python's capture's."""
    head, tail = '["NOTICE","', '"]'
    return head + "x" * (size - len(head) - len(tail)) + tail


def _compact(frame: Any) -> str:
    return json.dumps(frame, separators=(",", ":"), ensure_ascii=False)


async def _first(*waits: Awaitable[Any]) -> tuple[int, Any]:
    """Which of `waits` ended first, and what it gave; the others
    cancelled."""
    tasks = [asyncio.ensure_future(wait) for wait in waits]
    try:
        done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
    finally:
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
    first = next(at for at, task in enumerate(tasks) if task in done)
    return first, tasks[first].result()


class _Lenient(asyncio.StreamReader):
    """A connection's reader that reads what the client sent before it
    reset the connection, then ends.

    A client that closes with what the fake sent unread resets the
    connection once its close frame is sent. asyncio raises the reset
    before that frame: on a read, the reader drops what it buffered; on a
    write, the transport closes before it reads what the kernel holds. A
    server that reads as data comes, as the Rust harness's does, reads the
    frame: so does this reader, which takes what the kernel still holds
    of a plain connection, then ends as an end does."""

    def set_exception(self, exc: BaseException) -> None:
        if not isinstance(exc, ConnectionError):
            super().set_exception(exc)
            return
        self._salvaged()
        self.feed_eof()

    def _salvaged(self) -> None:
        """Feeds what the kernel still holds of a plain connection: the
        transport closes its socket only once its loss is told."""
        transport = self._transport
        if transport is None or transport.get_extra_info("ssl_object") is not None:
            return
        held = transport.get_extra_info("socket")
        if held is None:
            return
        with held.dup() as connection:
            while True:
                try:
                    data = connection.recv(1 << 16, socket.MSG_DONTWAIT)
                except OSError:
                    return
                if not data:
                    return
                self.feed_data(data)


class RelayFake:
    """A fake relay serving a case's `attempts`, in order; `presence`,
    whether the source announces its presence, which a session waits for
    before it is settled; `tls`, the TLS of its port over TLS, which it has
    only where it is given one.

    Bound when entered; it serves once the source's replay is known
    (``serve``): the native source is built on its ports first."""

    def __init__(
        self, attempts: list[dict[str, Any]], presence: bool, tls: ssl.SSLContext | None
    ) -> None:
        self.attempts = attempts
        self.presence = presence
        self._tls = tls
        self.ports = Ports()
        self.connections: list[dict[str, Any]] = []
        # What the client sent, in order: "AUTH" for its AUTH, an event's
        # kind for each event it published.
        self.sent: list[Any] = []
        self._sent_changed = asyncio.Event()
        self._arrived: asyncio.Queue[tuple[asyncio.StreamReader, asyncio.StreamWriter]] = (
            asyncio.Queue()
        )
        self._servers: list[asyncio.Server] = []
        self._main: asyncio.Server | None = None
        self._serving: set[asyncio.Task[None]] = set()
        self._task: asyncio.Task[None] | None = None
        self._since = now()
        self.replay: Any = None
        self.handled: Callable[[int], Awaitable[None]] | None = None

    async def __aenter__(self) -> RelayFake:
        self._main = await self._listening(0)
        other = await self._listening(0)
        self.ports.relay = self._main.sockets[0].getsockname()[1]
        self.ports.other = other.sockets[0].getsockname()[1]
        if self._tls is not None:
            secure = await self._listening(0, self._tls)
            self.ports.tls = secure.sockets[0].getsockname()[1]
        # Nothing listens for a first attempt refused, from the start.
        if self.attempts[0].get("refused") is True:
            self._close_main()
        return self

    async def __aexit__(self, *_: object) -> None:
        if self._task is not None:
            self._task.cancel()
            await asyncio.gather(self._task, return_exceptions=True)
        for server in self._servers:
            server.close()
        while not self._arrived.empty():
            _, writer = self._arrived.get_nowait()
            writer.close()
        for task in list(self._serving):
            task.cancel()
        await asyncio.gather(*self._serving, return_exceptions=True)

    async def _listening(self, port: int, tls: ssl.SSLContext | None = None) -> asyncio.Server:
        loop = asyncio.get_running_loop()

        def protocol() -> asyncio.StreamReaderProtocol:
            return asyncio.StreamReaderProtocol(_Lenient(), self._accepted)

        server = await loop.create_server(protocol, "127.0.0.1", port, ssl=tls)
        self._servers.append(server)
        return server

    def _accepted(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        self._arrived.put_nowait((reader, writer))

    def _close_main(self) -> None:
        """Stops listening on the relay's port at once: what was accepted
        stays, and the port may be bound again."""
        if self._main is not None:
            self._main.close()
            self._main = None

    def serve(self, replay: Any, handled: Callable[[int], Awaitable[None]]) -> None:
        """Serves the attempts, the source's waits `replay`'s; `handled`
        returns once the source handled so many events."""
        self.replay = replay
        self.handled = handled
        self._task = asyncio.ensure_future(self._drive())

    def client_sent(self, what: Any) -> None:
        self.sent.append(what)
        self._sent_changed.set()

    async def until_client_sent(self, what: Any) -> None:
        """Returns once the client sent `what`: "AUTH", or an event of that
        kind."""
        while what not in self.sent:
            self._sent_changed.clear()
            await self._sent_changed.wait()

    async def _drive(self) -> None:
        """One attempt after the other."""
        replay = self.replay
        taken = made = 0
        last = len(self.attempts) - 1
        for at, attempt in enumerate(self.attempts):
            refused = attempt.get("refused") is True
            if refused:
                self._close_main()
            elif self._main is None:
                self._main = await self._listening(self.ports.relay)
            replay.ready_for(made)
            if not refused and attempt.get("unreached") is not True:
                which, arrived = await _first(self._arrived.get(), replay.until_stopped())
                if which == 1:
                    return
                taken += 1
                served = _Served(self, attempt, taken, at == last)
                self.connections.append(await served.run(*arrived))
            if at == last:
                return
            if attempt.get("redirect") is None:
                # The next attempt is made ready once the source waits to
                # connect again.
                which, _ = await _first(replay.until_backed_off(made), replay.until_stopped())
                if which == 1:
                    return
                made += 1

    async def connections_written(self) -> list[dict[str, Any]]:
        """The connections the fake took, once each ended and the source
        stopped, as the fixture writes them: their ``Host``, path and
        frames, each event the client signed written ``<id>``, ``<sig>`` and
        ``<now>`` once it checked, the fake's ports written as their
        placeholders."""
        if self._task is not None:
            await self._task
        within = range(self._since, now() + 1)
        written = copy.deepcopy(self.connections)
        for connection in written:
            connection["host"] = self.ports.written(connection["host"])
            for frame in connection["frames"]:
                if "client" in frame:
                    frame["client"] = _client_frame_written(frame["client"], self.ports, within)
        return written


def _client_frame_written(frame: Any, ports: Ports, within: range) -> Any:
    """A frame the client sent, as the fixture writes it: the event of an
    AUTH or an EVENT once checked, the relay URL an AUTH names with its
    port's placeholder."""
    if not isinstance(frame, list) or frame[:1] not in (["AUTH"], ["EVENT"]) or len(frame) < 2:
        return frame
    event = frame[1]
    written = copy.deepcopy(event)
    for tag in written.get("tags", []) if isinstance(written, dict) else []:
        if isinstance(tag, list) and tag[:1] == ["relay"] and isinstance(tag[1], str):
            tag[1] = ports.written(tag[1])
    # The relay tag is signed as sent: the event is checked as sent.
    checked = copy.deepcopy(event)
    if signed_written(checked, within):
        for name in ("id", "sig", "created_at"):
            written[name] = checked[name]
        return [frame[0], written, *frame[2:]]
    return frame


class _Upgraded:
    """A connection's upgrade: its ``Host``, its path and query, its
    ``Authorization`` where it sent one, the extensions it offered
    (``Sec-WebSocket-Extensions``) where it offered any, none of which the
    fake agrees to, and the socket where it was accepted."""

    def __init__(
        self,
        host: str,
        path: str,
        socket: _Socket | None,
        authorization: str | None = None,
        extensions: str | None = None,
    ) -> None:
        self.host, self.path, self.socket = host, path, socket
        self.authorization, self.extensions = authorization, extensions

    def recorded(self, frames: list[dict[str, Any]]) -> dict[str, Any]:
        """The connection as the fixture records it, with its `frames`."""
        recorded: dict[str, Any] = {"host": self.host, "path": self.path, "frames": frames}
        if self.authorization is not None:
            recorded["authorization"] = self.authorization
        if self.extensions is not None:
            recorded["extensions"] = self.extensions
        return recorded


async def _upgraded(
    reader: asyncio.StreamReader,
    writer: asyncio.StreamWriter,
    answer: tuple[int, str | None] | None,
    ports: Ports,
) -> _Upgraded:
    """The upgrade the source asks: answered as `answer` says, or accepted
    where it says nothing and the request is an upgrade."""
    try:
        head = (await reader.readuntil(b"\r\n\r\n")).decode("latin-1")
    except (asyncio.IncompleteReadError, asyncio.LimitOverrunError, ConnectionError):
        return _Upgraded("", "", None)
    request_line, *lines = head.removesuffix("\r\n\r\n").split("\r\n")
    parts = request_line.split(" ")
    path = parts[1] if len(parts) == 3 else ""
    headers = {
        name.strip().lower(): value.strip()
        for name, _, value in (line.partition(":") for line in lines)
    }
    host = headers.get("host", "")
    authorization = headers.get("authorization")
    extensions = headers.get("sec-websocket-extensions")
    if answer is not None:
        status, location = answer
        try:
            phrase = HTTPStatus(status).phrase
        except ValueError:
            phrase = ""
        answered = [f"HTTP/1.1 {status} {phrase}"]
        if location is not None:
            answered.append(f"location: {ports.placed(location)}")
        writer.write(("\r\n".join(answered) + "\r\n\r\n").encode())
        with contextlib.suppress(ConnectionError):
            await writer.drain()
        return _Upgraded(host, path, None, authorization, extensions)
    key = headers.get("sec-websocket-key")
    if parts[:1] != ["GET"] or key is None:
        return _Upgraded(host, path, None, authorization, extensions)
    socket = _Socket(reader, writer)
    answered_key = _accepted_key(key)
    writer.write(
        (
            "HTTP/1.1 101 Switching Protocols\r\n"
            "Upgrade: websocket\r\n"
            "Connection: Upgrade\r\n"
            f"Sec-WebSocket-Accept: {answered_key}\r\n\r\n"
        ).encode()
    )
    try:
        await writer.drain()
    except ConnectionError:
        return _Upgraded(host, path, None, authorization, extensions)
    return _Upgraded(host, path, socket, authorization, extensions)


def _accepted_key(key: str) -> str:
    """The answer to a client's ``Sec-WebSocket-Key`` (RFC 6455)."""
    digest = hashlib.sha1((key + ACCEPT_KEY).encode()).digest()
    return base64.b64encode(digest).decode()


class _Served:
    """One connection served: the `number`-th the fake took, as `attempt`
    says, the case's `last` or not."""

    def __init__(self, fake: RelayFake, attempt: dict[str, Any], number: int, last: bool) -> None:
        self.fake = fake
        self.attempt = attempt
        self.number = number
        self.last = last
        self.frames: list[dict[str, Any]] = []
        # How many events were sent on the subscription.
        self.sent_events = 0
        # The id of the client's AUTH.
        self.auth_id = ""
        self.socket: _Socket | None = None
        # Whether the fake sent its close: nothing goes out after it.
        self.closing = False

    async def run(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> dict:
        try:
            return await self._run(reader, writer)
        finally:
            writer.close()

    async def _run(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> dict:
        answer = _answer_of(self.attempt)
        upgraded = await _upgraded(reader, writer, answer, self.fake.ports)
        if upgraded.socket is None:
            self.frames.append(_answered_frame(answer))
            return upgraded.recorded(self.frames)
        self.socket = upgraded.socket
        replay = self.fake.replay
        replay.connected(int(self.attempt.get("beats") or 0))
        if "at_challenge" in self.attempt:
            await self._send_raw(self.attempt["at_challenge"])
        elif self.attempt.get("challenge") is False:
            replay.not_answering(None)
        else:
            await self._send(["AUTH", f"roomkit-capture-challenge-{self.number}"])
        await self._exchange()
        return upgraded.recorded(self.frames)

    async def _write(self, text: str) -> None:
        if self.closing or self.socket is None:
            return
        with contextlib.suppress(ConnectionError):
            await self.socket.send(TEXT, text.encode())

    async def _send(self, frame: Any) -> None:
        self.frames.append({"relay": frame})
        await self._write(_compact(frame))

    async def _send_as(self, frame: Any, recorded: Any) -> None:
        self.frames.append({"relay": recorded})
        await self._write(_compact(frame))

    async def _send_raw(self, raw: dict[str, Any]) -> None:
        """Sends the frame `raw` writes as it is written, whatever it reads
        as: its ``text``, or a NOTICE of its ``size`` in bytes."""
        self.frames.append({"relay sends": raw})
        size = raw.get("size")
        await self._write(_notice_of(size) if isinstance(size, int) else raw["text"])

    async def _write_bytes(self, written: str) -> None:
        """Writes the bytes ``written`` spells in hex as they are, whatever
        frame they make, recorded."""
        self.frames.append({"relay writes": written})
        if self.closing or self.socket is None:
            return
        with contextlib.suppress(ConnectionError):
            self.socket.writer.write(bytes.fromhex(written))
            await self.socket.writer.drain()

    async def _close_with(self, code: int) -> None:
        self.frames.append({"relay closes": {"code": code, "reason": ""}})
        if self.closing or self.socket is None:
            return
        with contextlib.suppress(ConnectionError):
            await self.socket.send(CLOSE, struct.pack("!H", code))
        self.closing = True

    async def _exchange(self) -> None:
        """Reads the client's frames and answers them, and plays the
        session's script once it is settled, until the connection ends."""
        assert self.socket is not None
        subscribed = ended = False
        live = iter(self.attempt.get("live") or [])
        receiving: asyncio.Future[tuple[int, bytes] | None] | None = None
        try:
            while True:
                if receiving is None:
                    receiving = asyncio.ensure_future(self.socket.receive())
                step = asyncio.ensure_future(self._settled(subscribed and not ended))
                done, _ = await asyncio.wait({receiving, step}, return_when=asyncio.FIRST_COMPLETED)
                if receiving in done:
                    step.cancel()
                    await asyncio.gather(step, return_exceptions=True)
                    try:
                        received = receiving.result()
                    except OSError:
                        received = None
                    receiving = None
                    if received is None:
                        return
                    asked = await self._received(*received)
                    if asked is None:
                        return
                    subscribed |= asked
                    continue
                # A raw frame goes out with the event after it, which the
                # source handles, unless it left the connection.
                item = next(live, None)
                while isinstance(item, dict) and "raw" in item:
                    await self._send_raw(item["raw"])
                    item = next(live, None)
                if item is not None:
                    self.sent_events += 1
                    await self._send(["EVENT", SUBSCRIPTION, item])
                else:
                    ended = True
                    if await self._end():
                        return
        finally:
            if receiving is not None:
                receiving.cancel()
                await asyncio.gather(receiving, return_exceptions=True)

    async def _settled(self, subscribed: bool) -> None:
        """Returns once the session is settled: subscribed, the source
        waiting for its next heartbeat where it announces its presence,
        everything sent on the subscription handled."""
        if not subscribed:
            await asyncio.Future()
        if self.fake.presence:
            await self.fake.replay.until_heartbeat_parked()
        assert self.fake.handled is not None
        await self.fake.handled(self.sent_events)

    async def _received(self, opcode: int, payload: bytes) -> bool | None:
        """What the client sent, recorded and answered: whether it
        subscribed; None once it closed, the close's echo sent."""
        assert self.socket is not None
        if opcode == TEXT:
            return await self._answer(json.loads(payload))
        if opcode == CLOSE:
            code = struct.unpack("!H", payload[:2])[0] if len(payload) >= 2 else 1005
            reason = payload[2:].decode("utf-8", "replace")
            self.frames.append({"client closes": {"code": code, "reason": reason}})
            # The close handshake is done once the fake answered the
            # client's close, or read its answer to the fake's: the fake,
            # the server, closes the connection then (RFC 6455, 7.1.1).
            if not self.closing:
                with contextlib.suppress(ConnectionError):
                    await self.socket.send(CLOSE, payload)
                self.closing = True
            return None
        if opcode == PING and not self.closing:
            with contextlib.suppress(ConnectionError):
                await self.socket.send(PONG, payload)
        return False

    async def _end(self) -> bool:
        """Plays the attempt's ending, once its live events are handled and
        the connection lasted as long as the attempt says: whether the
        connection is gone."""
        ending = self.attempt.get("ending")
        if ending is not None:
            self.fake.replay.lasted(float(self.attempt.get("lasts") or 0.0))
        by = ending.get("by") if isinstance(ending, dict) else None
        if by == "closed":
            await self._send(["CLOSED", SUBSCRIPTION, ending["with"]])
        elif by == "close":
            await self._close_with(int(ending["with"]))
        elif by == "lost":
            self.frames.append({"relay drops the connection": True})
            return True
        elif self.last:
            self.fake.replay.played()
        return False

    async def _answer(self, frame: Any) -> bool | None:
        """Answers a frame of the client, recorded: whether it subscribed;
        None where the answer resets the connection."""
        self.frames.append({"client": frame})
        head = frame[0] if isinstance(frame, list) and frame else None
        body = frame[1] if isinstance(frame, list) and len(frame) > 1 else None
        event_id = body.get("id", "") if isinstance(body, dict) else ""
        if head == "AUTH":
            self.fake.client_sent("AUTH")
        elif head == "EVENT" and isinstance(body, dict):
            self.fake.client_sent(body.get("kind"))
        if head == "AUTH":
            self.auth_id = event_id if isinstance(event_id, str) else ""
            if "at_auth" in self.attempt:
                await self._send_raw(self.attempt["at_auth"])
                return False
            if self.attempt.get("close_at_auth") is not None:
                await self._close_with(int(self.attempt["close_at_auth"]))
                return False
            await self._answered(self.attempt.get("auth"), None)
        elif head == "EVENT" and isinstance(body, dict):
            kind = json.dumps(body.get("kind"))
            answer = (self.attempt.get("answers") or {}).get(kind)
            if isinstance(answer, dict) and answer.get("resets") is True:
                self._reset()
                return None
            await self._answered(answer, event_id if isinstance(event_id, str) else "")
        elif head == "REQ":
            for stored in self.attempt.get("stored") or []:
                self.sent_events += 1
                await self._send(["EVENT", SUBSCRIPTION, stored])
            await self._send(["EOSE", SUBSCRIPTION])
            return True
        return False

    def _reset(self) -> None:
        """Sets the connection to close with no linger, recorded: the
        client reads a reset once the fake closes it."""
        assert self.socket is not None
        self.frames.append({"relay resets the connection": True})
        held = self.socket.writer.get_extra_info("socket")
        held.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))

    async def _answered(self, answer: Any, event_id: str | None) -> None:
        """The OK `answer` says of the client's event (None: its AUTH):
        accepted with no words by default, none where it is not answered,
        the socket closed in its place where it ``closes``, bytes written in
        its place where it ``writes``. A wait for an OK the close ends is the
        source's to end: it is not marked unanswered."""
        answer = answer if isinstance(answer, dict) else {}
        if answer.get("answered") is False:
            self.fake.replay.not_answering(event_id)
            return
        if answer.get("closes") is not None:
            await self._close_with(int(answer["closes"]))
            return
        if isinstance(answer.get("writes"), str):
            await self._write_bytes(answer["writes"])
            return
        accepted = answer.get("accepted")
        accepted = accepted if isinstance(accepted, bool) else True
        message = answer.get("message")
        message = message if isinstance(message, str) else ""
        answered = self.auth_id if event_id is None else event_id
        await self._send_as(
            ["OK", answered, accepted, message], ["OK", "<answered id>", accepted, message]
        )


# -- A relay for the source's life --------------------------------------------------------


class LiveRelay:
    """A fake relay that answers whatever comes, for the tests of a source's
    life rather than of a recorded case: each connection is sent an AUTH,
    the client's AUTH and each event it publishes an OK, its REQ an EOSE.
    Each connection is recorded: what the client sent, in order, its
    subscription and how it ended (``{"client closes": code}``, or
    ``"dropped"`` where it ended without a close). ``push`` sends an event
    on each subscription open; ``until`` waits for what the tests expect.
    Built with ``answers_presence=False``, it never answers the agent's
    presence."""

    def __init__(self, *, answers_presence: bool = True) -> None:
        self._answers_presence = answers_presence
        self.connections: list[dict[str, Any]] = []
        self.url = ""
        self._changed = asyncio.Event()
        self._server: asyncio.Server | None = None
        self._serving: set[asyncio.Task[Any]] = set()

    async def __aenter__(self) -> LiveRelay:
        self._server = await asyncio.start_server(self._served, "127.0.0.1", 0)
        self.url = f"ws://127.0.0.1:{self._server.sockets[0].getsockname()[1]}"
        return self

    async def __aexit__(self, *_: object) -> None:
        if self._server is not None:
            self._server.close()
        for task in list(self._serving):
            task.cancel()
        await asyncio.gather(*self._serving, return_exceptions=True)

    async def until(self, holds: Callable[[], bool]) -> None:
        """Returns once `holds` does, read again as each connection changes."""
        while not holds():
            self._changed.clear()
            await self._changed.wait()

    def subscribed(self, count: int) -> bool:
        """Whether `count` connections subscribed, the last of them open."""
        return (
            len(self.connections) >= count
            and self.connections[count - 1]["subscription"] is not None
            and self.connections[count - 1]["ended"] is None
        )

    def ended(self, count: int) -> bool:
        """Whether `count` connections came, the last of them ended."""
        return len(self.connections) >= count and self.connections[count - 1]["ended"] is not None

    async def push(self, event: dict[str, Any]) -> None:
        """Sends `event` on each subscription open."""
        for connection in self.connections:
            if connection["ended"] is None and connection["subscription"] is not None:
                frame = ["EVENT", connection["subscription"], event]
                with contextlib.suppress(ConnectionError):
                    await connection["socket"].send(TEXT, _compact(frame).encode())

    async def _served(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        task = asyncio.current_task()
        assert task is not None
        self._serving.add(task)
        socket = _Socket(reader, writer)
        connection: dict[str, Any] = {
            "said": [],
            "subscription": None,
            "ended": None,
            "socket": socket,
        }
        try:
            if not await socket.accept():
                return
            self.connections.append(connection)
            await socket.send(TEXT, _compact(["AUTH", "live-challenge"]).encode())
            connection["ended"] = await self._exchanged(connection, socket)
        except ConnectionError:
            connection["ended"] = "dropped"
        finally:
            if connection["ended"] is None:
                connection["ended"] = "dropped"
            writer.close()
            self._serving.discard(task)
            self._changed.set()

    async def _exchanged(self, connection: dict[str, Any], socket: _Socket) -> Any:
        """Answers the client's frames until the connection ends: how it
        ended."""
        while (received := await socket.receive()) is not None:
            opcode, payload = received
            if opcode == CLOSE:
                code = struct.unpack("!H", payload[:2])[0] if len(payload) >= 2 else 1005
                with contextlib.suppress(ConnectionError):
                    await socket.send(CLOSE, payload)
                return {"client closes": code}
            if opcode == PING:
                await socket.send(PONG, payload)
            elif opcode == TEXT:
                await self._answered(connection, socket, json.loads(payload))
        return "dropped"

    def _answers(self, event: dict[str, Any]) -> bool:
        """Whether the relay answers `event`, published by the client."""
        return self._answers_presence or event.get("kind") != KIND_PRESENCE

    async def _answered(self, connection: dict[str, Any], socket: _Socket, frame: Any) -> None:
        """Records and answers a frame of the client."""
        connection["said"].append(frame)
        self._changed.set()
        head = frame[0] if isinstance(frame, list) and frame else None
        if head == "AUTH" or (head == "EVENT" and self._answers(frame[1])):
            answer = ["OK", frame[1].get("id", ""), True, ""]
            await socket.send(TEXT, _compact(answer).encode())
        elif head == "REQ":
            await socket.send(TEXT, _compact(["EOSE", frame[1]]).encode())
            connection["subscription"] = frame[1]
            self._changed.set()
