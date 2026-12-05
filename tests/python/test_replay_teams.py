"""The recorded Teams cases replayed through the package's
``BotFrameworkTeams``.

Each case of ``python_teams_cases.json``, captured on RoomKit's own
``BotFrameworkTeamsProvider``, is asked of the package's provider against a
local fake of Entra and of the connector: the requests sent, the result or
the exception, the waits, the measures and what the store keeps are
Python's, as the Rust replay finds them. Each case of
``python_teams_signature_cases.json`` is asked of its ``verify_signature``,
each of ``python_teams_inbound_cases.json`` of its readers, and each of
``python_teams_config_cases.json`` of its ``TeamsConfig``.

Every case given otherwise is named, with the start of each difference, as
the Rust replay names it.
"""

from __future__ import annotations

import unittest

from teams_replay import every_activity, every_call, every_configuration, every_signature


class EveryCallReplaysAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_calls(self) -> None:
        counts, wrong = await every_call()
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 74, "named": 6})

    async def test_signatures(self) -> None:
        counts, wrong = await every_signature()
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 64, "named": 1})


class EveryReadingIsAsPython(unittest.TestCase):
    def test_activities(self) -> None:
        counts, wrong = every_activity()
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 83})

    def test_configurations(self) -> None:
        counts, wrong = every_configuration()
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 16})


if __name__ == "__main__":
    unittest.main()
