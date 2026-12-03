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
replay holds them.
"""

from __future__ import annotations

import unittest

from buzz_replay import every_inbound, every_send


class EveryCallReplaysAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_the_provider(self) -> None:
        # Each failed request is logged as RoomKit's provider logs it.
        with self.assertLogs("roomkit.providers.buzz", "WARNING"):
            counts, wrong = await every_send()
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 51, "named": 2})


class EverySessionAndReadingIsAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_the_source_and_the_readers(self) -> None:
        with self.assertLogs("roomkit.sources.buzz", "WARNING"):
            counts, wrong = await every_inbound()
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 206, "named": 10, "the crate's": 30})


if __name__ == "__main__":
    unittest.main()
