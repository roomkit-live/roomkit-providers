"""A local fake of Discord's gateway for the Python tests: the frames of a
fixture's session served over plain WebSocket on the loopback, as the Rust
harness's ``GatewayFake`` serves them (``harness::discord`` of
``crates/roomkit-providers-client``).

To each connection it sends HELLO; on IDENTIFY, where the case's gateway is
ready, READY and a ``GUILD_CREATE`` of each of its guilds; it acknowledges
each heartbeat, answers RESUME with RESUMED, and sends each frame a test
dispatches. It can hold READY until a test sends it, send nothing at all,
leave a client's close unanswered, and close a connection with a code of
Discord's. The WebSocket protocol is written here, on asyncio's streams:
the tests install no WebSocket library.
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import copy
import hashlib
import json
import struct
from dataclasses import dataclass, field
from typing import Any

# The key a server's handshake answer is made of (RFC 6455, section 1.3).
ACCEPT_KEY = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
# The opcodes of a WebSocket frame.
TEXT, CLOSE, PING, PONG = 0x1, 0x8, 0x9, 0xA
# How long a test waits for what it expects before it fails.
DEADLINE = 10.0


@dataclass
class Script:
    """What the fake serves each connection: HELLO, then READY and the
    ``GUILD_CREATE`` of each guild a ready gateway names; none for one that
    sends no READY."""

    hello: dict[str, Any]
    ready: list[dict[str, Any]] = field(default_factory=list)

    @classmethod
    def of(cls, session: dict[str, Any], gateway: dict[str, Any]) -> Script:
        frames = session["frames"]
        hello = frames[0]
        assert hello["op"] == 10, "the session starts with HELLO"
        if gateway.get("ready") is not True:
            return cls(hello)
        ready = next(frame for frame in frames if frame["t"] == "READY")
        named = [guild["id"] for guild in gateway["guilds"]]
        in_ready = {guild["id"] for guild in ready["d"]["guilds"]}
        assert in_ready == set(named), "the session's READY names the case's guilds"
        return cls(hello, [ready, *(_created(frames, guild) for guild in gateway["guilds"])])


def _created(frames: list[dict[str, Any]], guild: dict[str, Any]) -> dict[str, Any]:
    """The ``GUILD_CREATE`` of `guild`, a guild a case's gateway names: of
    its id, in the form the case makes it known, its channels those the
    case names, in order. The cases may make one guild known in more than
    one form."""
    named = [channel["id"] for channel in guild["channels"]]
    return next(
        frame
        for frame in frames
        if frame["t"] == "GUILD_CREATE"
        and frame["d"]["id"] == guild["id"]
        and [channel["id"] for channel in frame["d"]["channels"]] == named
    )


def _framed(opcode: int, payload: bytes) -> bytes:
    """`payload` as one frame of `opcode`, whole and unmasked, as a server
    sends one."""
    length = len(payload)
    if length < 126:
        head = struct.pack("!BB", 0x80 | opcode, length)
    elif length < 1 << 16:
        head = struct.pack("!BBH", 0x80 | opcode, 126, length)
    else:
        head = struct.pack("!BBQ", 0x80 | opcode, 127, length)
    return head + payload


class _Socket:
    """One connection's WebSocket, its frames read and written here."""

    def __init__(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        self.reader = reader
        self.writer = writer

    async def accept(self) -> bool:
        """Answers the client's upgrade request: whether it was one."""
        try:
            head = await self.reader.readuntil(b"\r\n\r\n")
        except (asyncio.IncompleteReadError, asyncio.LimitOverrunError):
            return False
        lines = head.decode("latin-1").split("\r\n")
        headers = {
            name.strip().lower(): value.strip()
            for name, _, value in (line.partition(":") for line in lines[1:] if line)
        }
        key = headers.get("sec-websocket-key")
        if key is None:
            return False
        accept = base64.b64encode(hashlib.sha1((key + ACCEPT_KEY).encode()).digest()).decode()
        self.writer.write(
            (
                "HTTP/1.1 101 Switching Protocols\r\n"
                "Upgrade: websocket\r\n"
                "Connection: Upgrade\r\n"
                f"Sec-WebSocket-Accept: {accept}\r\n\r\n"
            ).encode()
        )
        await self.writer.drain()
        return True

    async def send(self, opcode: int, payload: bytes) -> None:
        """Sends one frame, whole and unmasked, as a server sends one."""
        self.writer.write(_framed(opcode, payload))
        await self.writer.drain()

    async def send_json(self, frame: dict[str, Any]) -> None:
        await self.send(TEXT, json.dumps(frame).encode())

    async def send_all_json(self, frames: list[dict[str, Any]]) -> None:
        """Sends `frames`, each a text frame, in one write: the client reads
        them together."""
        self.writer.write(b"".join(_framed(TEXT, json.dumps(frame).encode()) for frame in frames))
        await self.writer.drain()

    async def receive(self) -> tuple[int, bytes] | None:
        """The next message of the client, its fragments joined: its opcode
        and its payload; None once the connection ended."""
        opcode, payload = None, b""
        try:
            while True:
                first, second = await self.reader.readexactly(2)
                length = second & 0x7F
                if length == 126:
                    (length,) = struct.unpack("!H", await self.reader.readexactly(2))
                elif length == 127:
                    (length,) = struct.unpack("!Q", await self.reader.readexactly(8))
                mask = await self.reader.readexactly(4) if second & 0x80 else b"\0\0\0\0"
                data = await self.reader.readexactly(length)
                data = bytes(byte ^ mask[at % 4] for at, byte in enumerate(data))
                if opcode is None or first & 0x0F:
                    opcode = first & 0x0F
                payload += data
                if first & 0x80:
                    return opcode, payload
        except (asyncio.IncompleteReadError, ConnectionError):
            return None

    async def close(self, code: int, reason: str = "") -> None:
        """Sends a close frame of `code`, then ends the connection."""
        with contextlib.suppress(ConnectionError):
            await self.send(CLOSE, struct.pack("!H", code) + reason.encode())
        self.writer.close()


class GatewayFake:
    """A fake of Discord's gateway on a loopback port of its own, serving
    `session`'s frames as the case's `gateway` names them: READY held, where
    `ready_held`, until the test sends it (``send_ready``); nothing sent,
    not even HELLO, where `silent`, the client waiting for Discord as long
    as its connection lasts; a client's close never answered, where
    `close_unanswered`, the connection served until the client ends it."""

    def __init__(
        self,
        session: dict[str, Any],
        gateway: dict[str, Any],
        *,
        ready_held: bool = False,
        silent: bool = False,
        close_unanswered: bool = False,
    ) -> None:
        self.script = Script.of(session, gateway)
        self._silent = silent
        self._close_unanswered = close_unanswered
        self.identifies: list[dict[str, Any]] = []
        # Each close a client sent: its code (None where it names none), and
        # its reason.
        self.closes: list[tuple[int | None, bytes]] = []
        self.port = 0
        self._server: asyncio.Server | None = None
        self._socket: _Socket | None = None
        self._connected = asyncio.Event()
        self._identified = asyncio.Event()
        self._asked = asyncio.Event()
        self._ready = asyncio.Event()
        if not ready_held:
            self._ready.set()
        self._serving: set[asyncio.Task[None]] = set()
        self._last = 0

    @property
    def url(self) -> str:
        return f"ws://127.0.0.1:{self.port}"

    async def __aenter__(self) -> GatewayFake:
        self._server = await asyncio.start_server(self._accepted, "127.0.0.1", 0)
        self.port = self._server.sockets[0].getsockname()[1]
        if self.script.ready:
            ready = self.script.ready[0] = copy.deepcopy(self.script.ready[0])
            # A resume stays on the machine.
            ready["d"]["resume_gateway_url"] = self.url
        return self

    async def __aexit__(self, *_: object) -> None:
        if self._server is not None:
            self._server.close()
        for task in list(self._serving):
            task.cancel()
        await asyncio.gather(*self._serving, return_exceptions=True)

    async def connected(self) -> None:
        """Returns once a client's connection was upgraded to WebSocket."""
        await asyncio.wait_for(self._connected.wait(), DEADLINE)

    async def identified(self) -> None:
        """Returns once a client identified, and was answered."""
        await asyncio.wait_for(self._identified.wait(), DEADLINE)

    async def asked(self) -> None:
        """Returns once a client sent IDENTIFY, answered or not."""
        await asyncio.wait_for(self._asked.wait(), DEADLINE)

    def send_ready(self) -> None:
        """Sends READY, held until now, to the client that identified."""
        self._ready.set()

    async def ended(self) -> None:
        """Returns once every connection ended."""
        async with asyncio.timeout(DEADLINE):
            while self._serving:
                await asyncio.wait(set(self._serving))

    async def dispatch(self, frame: dict[str, Any]) -> None:
        """Sends `frame`, a dispatch, to the client connected."""
        await asyncio.wait_for(self._connected.wait(), DEADLINE)
        assert self._socket is not None
        self._last = max(self._last, frame.get("s") or 0)
        await self._socket.send_json(frame)

    async def close(self, code: int, reason: str) -> None:
        """Closes the client's connection with Discord's `code`."""
        await asyncio.wait_for(self._connected.wait(), DEADLINE)
        assert self._socket is not None
        await self._socket.close(code, reason)

    def _accepted(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        task = asyncio.ensure_future(self._serve(_Socket(reader, writer)))
        self._serving.add(task)
        task.add_done_callback(self._serving.discard)

    async def _serve(self, socket: _Socket) -> None:
        """Serves one connection to its end."""
        try:
            if not await socket.accept():
                return
            self._socket = socket
            self._connected.set()
            if not self._silent:
                await socket.send_json(self.script.hello)
            while (received := await socket.receive()) is not None:
                opcode, payload = received
                if opcode == CLOSE:
                    code = struct.unpack("!H", payload[:2])[0] if len(payload) >= 2 else None
                    self.closes.append((code, payload[2:]))
                if opcode == CLOSE and self._close_unanswered:
                    continue
                if opcode == CLOSE:
                    code = payload[:2] if len(payload) >= 2 else struct.pack("!H", 1000)
                    await socket.close(struct.unpack("!H", code)[0])
                    return
                if opcode == PING:
                    await socket.send(PONG, payload)
                elif opcode == TEXT:
                    await self._answered(socket, json.loads(payload))
        finally:
            socket.writer.close()
            if self._socket is socket:
                self._socket = None
                self._connected.clear()

    async def _answered(self, socket: _Socket, sent: dict[str, Any]) -> None:
        """Answers what the client sent: IDENTIFY with the session's frames,
        a heartbeat with its acknowledgement, RESUME with RESUMED."""
        op = sent.get("op")
        if op == 2:
            self.identifies.append(sent)
            self._asked.set()
            await self._ready.wait()
            # READY and the guilds in one write, as Discord's arrive at once:
            # the client reads them all before any wait of its own.
            for frame in self.script.ready:
                self._last = max(self._last, frame.get("s") or 0)
            await socket.send_all_json(self.script.ready)
            self._identified.set()
        elif op == 1:
            await socket.send_json({"op": 11})
        elif op == 6:
            await socket.send_json({"op": 0, "s": self._last, "t": "RESUMED", "d": {}})
