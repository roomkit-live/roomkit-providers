"""What stands between RoomKit's Python Buzz relay source and the fake relay
in a case of ``generate_buzz_cases.py`` that reaches it otherwise than
directly: a proxy the environment names, and TLS.

- ``ProxyFake``: an HTTP proxy on 127.0.0.1, plain and over TLS, that
  answers each ``CONNECT`` as the case's script says: it carries the tunnel
  to the address the client asked for (``TUNNEL``), to the fake relay for a
  host name (no name resolves where the capture runs), refuses it with a
  status (an ``int``), or reads it and closes the connection with no answer
  (``CLOSES``). It records each request it read: its method, its target and
  its header lines in order, the user agent written ``<user agent>``.
- ``Authority``: a certificate authority made for the run, its key in
  memory and in a temporary directory removed at the end, and the TLS of
  the fakes it signs for, 127.0.0.1; a case trusts it through
  ``SSL_CERT_FILE``.
- ``Ports``: the ports of a run's fakes and the placeholders the fixture
  writes for them.
"""

from __future__ import annotations

import asyncio
import contextlib
import datetime
import http
import ipaddress
import ssl
import tempfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

# What the proxy does with a CONNECT: carries the tunnel, or reads it and
# closes the connection with no answer. A number refuses it with that
# status.
TUNNEL = "tunnel"
CLOSES = "closes"

# What stands for the user agent a client sends a proxy: websockets' own,
# which names Python's version.
USER_AGENT = "<user agent>"

# What stands for the file of the run's authority, in a case's environment.
AUTHORITY_FILE = "<authority file>"

# The answer of a proxy that carries the tunnel.
ESTABLISHED = b"HTTP/1.1 200 Connection established\r\n\r\n"


class Authority:
    """A certificate authority of the run's own, and the TLS of a server on
    127.0.0.1 it signs for. Its files are written in a temporary directory,
    removed by ``close``."""

    def __init__(self) -> None:
        self._directory = tempfile.TemporaryDirectory(prefix="buzz-capture-")
        root = Path(self._directory.name)
        now = datetime.datetime.now(datetime.UTC)
        key = ec.generate_private_key(ec.SECP256R1())
        name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "authority of the capture")])
        certificate = (
            self._builder(name, name, key.public_key(), now)
            .add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
            .add_extension(
                x509.KeyUsage(False, False, False, False, False, True, True, False, False),
                critical=True,
            )
            .sign(key, hashes.SHA256())
        )
        server_key = ec.generate_private_key(ec.SECP256R1())
        server = (
            self._builder(
                x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "127.0.0.1")]),
                name,
                server_key.public_key(),
                now,
            )
            .add_extension(
                x509.SubjectAlternativeName([x509.IPAddress(ipaddress.ip_address("127.0.0.1"))]),
                critical=False,
            )
            .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
            .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
            .add_extension(
                x509.AuthorityKeyIdentifier.from_issuer_public_key(key.public_key()),
                critical=False,
            )
            .sign(key, hashes.SHA256())
        )
        self.file = root / "authority.pem"
        self.file.write_bytes(certificate.public_bytes(serialization.Encoding.PEM))
        chain, private = root / "server.pem", root / "server.key"
        chain.write_bytes(server.public_bytes(serialization.Encoding.PEM))
        private.write_bytes(
            server_key.private_bytes(
                serialization.Encoding.PEM,
                serialization.PrivateFormat.PKCS8,
                serialization.NoEncryption(),
            )
        )
        self.serving = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.serving.load_cert_chain(chain, private)

    @staticmethod
    def _builder(
        subject: x509.Name, issuer: x509.Name, key: Any, now: datetime.datetime
    ) -> x509.CertificateBuilder:
        return (
            x509.CertificateBuilder()
            .subject_name(subject)
            .issuer_name(issuer)
            .public_key(key)
            .serial_number(x509.random_serial_number())
            .not_valid_before(now - datetime.timedelta(hours=1))
            .not_valid_after(now + datetime.timedelta(days=1))
            .add_extension(x509.SubjectKeyIdentifier.from_public_key(key), critical=False)
        )

    def close(self) -> None:
        self._directory.cleanup()


@dataclass
class ProxyFake:
    """An HTTP proxy on 127.0.0.1, plain (``port``) and over TLS
    (``tls_port``), answering the CONNECTs of one case as its script says."""

    tls: ssl.SSLContext
    port: int = 0
    tls_port: int = 0
    replies: tuple[str | int, ...] = ()
    # Where a tunnel to a host name leads: the fake relay's port.
    stand_in: int = 0
    taken: list[dict[str, Any]] = field(default_factory=list)
    unexpected: list[str] = field(default_factory=list)
    _servers: list[asyncio.Server] = field(default_factory=list)
    _open: list[asyncio.StreamWriter] = field(default_factory=list)

    async def start(self) -> None:
        plain = await asyncio.start_server(self._accepted, "127.0.0.1", 0)
        secure = await asyncio.start_server(self._accepted, "127.0.0.1", 0, ssl=self.tls)
        self._servers = [plain, secure]
        self.port = plain.sockets[0].getsockname()[1]
        self.tls_port = secure.sockets[0].getsockname()[1]

    async def close(self) -> None:
        for server in self._servers:
            server.close()
        for writer in self._open:
            writer.transport.abort()
        for server in self._servers:
            await server.wait_closed()

    def serve(self, replies: tuple[str | int, ...]) -> None:
        self.replies = replies
        self.taken = []
        self.unexpected = []

    def all_asked_for(self, name: str) -> None:
        if self.unexpected:
            raise AssertionError(f"{name}: {self.unexpected}")
        if len(self.taken) != len(self.replies):
            raise AssertionError(f"{name}: {len(self.replies)} CONNECTs scripted, not all asked")

    async def _accepted(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        self._open.append(writer)
        try:
            head = await reader.readuntil(b"\r\n\r\n")
        except (asyncio.IncompleteReadError, ConnectionError, ssl.SSLError):
            writer.close()
            return
        lines = head.decode("latin-1").split("\r\n")
        method, target, _ = lines[0].split(" ", 2)
        headers = []
        for line in lines[1:]:
            if line:
                name, _, value = line.partition(":")
                name = name.strip().lower()
                headers.append([name, USER_AGENT if name == "user-agent" else value.strip()])
        at = len(self.taken)
        self.taken.append({"method": method, "target": target, "headers": headers})
        if at >= len(self.replies):
            self.unexpected.append(f"CONNECT {at + 1}: more than the case scripts")
            writer.close()
            return
        reply = self.replies[at]
        if reply == TUNNEL:
            await self._tunnel(target, reader, writer)
        elif reply == CLOSES:
            writer.close()
        else:
            phrase = http.HTTPStatus(int(reply)).phrase
            answer = f"HTTP/1.1 {reply} {phrase}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            writer.write(answer.encode("latin-1"))
            with contextlib.suppress(ConnectionError):
                await writer.drain()
            writer.close()

    async def _tunnel(
        self, target: str, reader: asyncio.StreamReader, writer: asyncio.StreamWriter
    ) -> None:
        """Carries the bytes between the client and ``target`` until one of
        them ends."""
        host, _, port = target.rpartition(":")
        try:
            ipaddress.ip_address(host.strip("[]"))
        except ValueError:
            host, port = "127.0.0.1", str(self.stand_in)
        try:
            server_reader, server_writer = await asyncio.open_connection(host, int(port))
        except OSError:
            writer.close()
            return
        self._open.append(server_writer)
        writer.write(ESTABLISHED)
        await asyncio.gather(carried(reader, server_writer), carried(server_reader, writer))


async def carried(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
    """What ``reader`` reads, written to ``writer`` until it ends; then
    ``writer`` is closed."""
    with contextlib.suppress(ConnectionError, ssl.SSLError):
        while data := await reader.read(65536):
            writer.write(data)
            await writer.drain()
    writer.close()


@dataclass(frozen=True)
class Ports:
    """The ports of a run's fakes, each by the placeholder the fixture writes
    for it: the relay's (where the case's relay URL names it), the relay's
    other port and its TLS port, the proxy's plain and TLS ports, and a port
    nothing listens on."""

    relay: int
    other: int = 0
    tls: int = 0
    proxy: int = 0
    proxy_tls: int = 0
    closed: int = 0

    def placeholders(self) -> dict[int, str]:
        """Each port by its placeholder; the relay's wins where a case's relay
        URL names the closed port."""
        named = {
            self.other: "<other port>",
            self.tls: "<tls port>",
            self.proxy: "<proxy port>",
            self.proxy_tls: "<proxy tls port>",
            self.closed: "<closed port>",
            self.relay: "<port>",
        }
        named.pop(0, None)
        return named

    def placed(self, text: str, authority: Path | None = None) -> str:
        """``text`` with each placeholder written as its port, and the
        authority's file where it is named."""
        for port, placeholder in self.placeholders().items():
            text = text.replace(placeholder, str(port))
        if authority is not None:
            text = text.replace(AUTHORITY_FILE, str(authority))
        return text
