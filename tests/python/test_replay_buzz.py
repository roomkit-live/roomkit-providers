"""The recorded Buzz cases replayed through the package's relay source,
provider and readers.

Each case of ``python_buzz_cases.json``, captured on RoomKit's own
``BuzzProvider``, is asked of the package's ``Buzz`` as RoomKit's
``BuzzChannel`` asks it, its requests sent to a local fake of the relay's
HTTP bridge: the requests posted and the result given are Python's, as the
Rust replay finds them. Each case of ``python_buzz_inbound_cases.json`` is a
session of the package's ``BuzzRelay`` with a local fake of a relay, or a
call of one of its readers: the frames exchanged, the waits, the statuses,
the health, the messages emitted, the reactions and the owner's commands
handed on, and what each reader reads, are Python's. Every case given
otherwise is named, with the start of each difference, as the Rust replay
names it (``buzz_replay``). websockets' readers of a relay URL and of a
proxy are the crate's alone: the package calls neither, and the crate's
replay holds them. websockets offers compression in every upgrade, which
the native source does not: Python's offer is set apart from each
connection, as the Rust replay sets it apart, and the native source's
offer is compared, none.
"""

from __future__ import annotations

import asyncio
import unittest

from buzz_relay import RelayFake
from buzz_replay import PYTHON_OFFERS, every_inbound, every_send

# How long a test waits for what it expects before it fails.
DEADLINE = 10.0


class EveryCallReplaysAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_the_provider(self) -> None:
        # Each failed request is logged as RoomKit's provider logs it.
        with self.assertLogs("roomkit.providers.buzz", "WARNING"):
            counts, wrong = await every_send()
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 81, "named": 3})


class EverySessionAndReadingIsAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_the_source_and_the_readers(self) -> None:
        with self.assertLogs("roomkit.sources.buzz", "WARNING"):
            counts, wrong = await every_inbound()
        self.assertEqual(wrong, [])
        expected = {"as Python": 239, "named": 4, "the crate's": 38}
        self.assertEqual(counts, {**expected, "connections offering compression": 272})


class _Unstopped:
    """The waits of a source that never stops: the fake serves its one
    attempt, then ends."""

    def ready_for(self, made: int) -> None:
        pass

    async def until_stopped(self) -> None:
        await asyncio.get_running_loop().create_future()


async def _none_handled(count: int) -> None:
    pass


class TheFakeRecordsWhatIsOffered(unittest.IsolatedAsyncioTestCase):
    # What the native source offers is read, not assumed: the fake records
    # an upgrade's offer, as the Rust replay's fake does
    # (the_fake_records_the_extensions_an_upgrade_offers).
    async def test_the_fake_records_the_extensions_an_upgrade_offers(self) -> None:
        async with RelayFake([{"upgrade_refused": 403}], False, None) as fake:
            fake.serve(_Unstopped(), _none_handled)
            reader, writer = await asyncio.open_connection("127.0.0.1", fake.ports.relay)
            upgrade = (
                "GET / HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{fake.ports.relay}\r\n"
                "Upgrade: websocket\r\n"
                "Connection: Upgrade\r\n"
                "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
                "Sec-WebSocket-Version: 13\r\n"
                f"Sec-WebSocket-Extensions: {PYTHON_OFFERS}\r\n\r\n"
            )
            writer.write(upgrade.encode())
            await writer.drain()
            answer = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), DEADLINE)
            writer.close()
            await writer.wait_closed()
            connections = await asyncio.wait_for(fake.connections_written(), DEADLINE)
        self.assertTrue(answer.startswith(b"HTTP/1.1 403 "), answer)
        self.assertEqual(connections[0]["extensions"], PYTHON_OFFERS)


if __name__ == "__main__":
    unittest.main()
