"""The package's Discord gateway and bot as RoomKit's source and provider
behave beyond the recorded cases: what they log where RoomKit's log, and
how the gateway's start and stop go, against a local fake of Discord's
gateway.
"""

from __future__ import annotations

import asyncio
import copy
import unittest
from typing import Any

from discord_gateway import DEADLINE, GatewayFake
from discord_replay import driven, event_of, fixture, replay_send, started
from fake_endpoint import Fake
from roomkit.models.delivery import InboundMessage
from roomkit.providers.ai import ProviderError
from roomkit_providers.discord import bot

TOKEN = "placeholder-not-a-key"
LOGGER = "roomkit_providers.discord"


def case_named(cases: dict[str, Any], name: str) -> dict[str, Any]:
    return next(case for case in cases["cases"] if case["name"] == name)


class Arrivals:
    """What a started gateway emitted, awaited one by one."""

    def __init__(self) -> None:
        self.emitted: list[InboundMessage] = []
        self._arrived = asyncio.Event()

    async def emit(self, message: InboundMessage) -> None:
        self.emitted.append(message)
        self._arrived.set()

    async def first(self) -> InboundMessage:
        await asyncio.wait_for(self._arrived.wait(), DEADLINE)
        return self.emitted[0]


class LoggedTests(unittest.IsolatedAsyncioTestCase):
    # A message whose first attachment RoomKit's MediaContent refuses makes
    # RoomKit's default parser raise, which discord.py logs as an error: the
    # package logs it as an error, with the reason, and emits nothing of it.
    async def test_a_refused_first_attachment_is_logged_as_an_error(self) -> None:
        inbound = fixture("inbound")
        picture = case_named(inbound, "a_picture_and_its_text")
        text = case_named(inbound, "a_text_in_a_guild")
        refused = copy.deepcopy(picture["request"]["frame"])
        refused["d"]["attachments"][0]["url"] = "ftp://cdn.example/a.png"
        arrivals = Arrivals()
        built = bot.DiscordConfig(bot_token=TOKEN)
        async with (
            Fake() as rest,
            GatewayFake(inbound["session"], picture["config"]["gateway"]) as fake,
        ):
            gateway, _, _ = driven(built, fake.url, rest.port)
            running = await started(gateway, arrivals.emit, fake)
            with self.assertLogs(LOGGER, "ERROR") as logged:
                await fake.dispatch(refused)
                await fake.dispatch(text["request"]["frame"])
                read = await arrivals.first()
            await gateway.stop()
            await asyncio.wait_for(running, DEADLINE)
        self.assertEqual(read.content.body, "Hello, is my order shipped?")
        self.assertEqual(len(arrivals.emitted), 1)
        [record] = logged.records
        said = record.getMessage()
        self.assertIn(refused["d"]["id"], said)
        self.assertIn("URL must be a link", said)

    # A send Discord refuses is logged as RoomKit's provider logs it: a
    # warning, of the channel's lookup or of the send, in discord.py's
    # words. A send refused before any request logs nothing.
    async def test_a_refused_send_is_logged_as_roomkit_logs_it(self) -> None:
        sends = fixture()
        warned = {
            "a_send_forbidden": "Discord send failed: 403 Forbidden (error code: 50013): "
            "Missing Permissions",
            "a_channel_read_unavailable": "Discord channel lookup failed: 503 Service "
            "Unavailable (error code: 0): upstream connect error",
        }
        async with Fake() as fake:
            for name, warning in warned.items():
                with self.subTest(name), self.assertLogs(LOGGER, "WARNING") as logged:
                    await replay_send(case_named(sends, name), sends["session"], fake)
                self.assertEqual([record.getMessage() for record in logged.records], [warning])
            for name in ("an_unknown_channel", "a_source_never_started"):
                with self.subTest(name), self.assertNoLogs(LOGGER, "WARNING"):
                    await replay_send(case_named(sends, name), sends["session"], fake)


class ProviderTests(unittest.IsolatedAsyncioTestCase):
    # An event the native bot refuses before it sends (an index or a chain
    # depth past 64 bits) raises RoomKit's ProviderError, as every failure
    # of the bot does: never the package's own exception.
    async def test_an_event_the_bot_refuses_raises_roomkit_s_error(self) -> None:
        provider = bot.DiscordBot(bot.DiscordGateway(bot.DiscordConfig(bot_token=TOKEN)))
        event = event_of({"type": "text", "body": "Hello"}, None)
        for past in ({"index": 2**64}, {"chain_depth": 2**64}):
            with self.subTest(past), self.assertRaises(ProviderError) as raised:
                await provider.send(event.model_copy(update=past), "1")
            self.assertIs(type(raised.exception), ProviderError)
            self.assertIn("the event does not read", str(raised.exception))
        await provider.close()


if __name__ == "__main__":
    unittest.main()
