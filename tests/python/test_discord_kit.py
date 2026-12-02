"""A RoomKit kit over the package's Discord gateway and bot, as an
integrator wires RoomKit's own: the gateway attached as the kit's source,
the bot given to RoomKit's ``DiscordChannel``. The gateway connects to a
local fake of Discord's gateway, the bot's requests go to a local fake of
Discord's REST API. Everything is observed through RoomKit: the room's
events, the kit's framework events and telemetry, and the requests the
fake was sent."""

from __future__ import annotations

import asyncio
import json
import unittest

from discord_gateway import DEADLINE, GatewayFake
from discord_replay import driven, fixture
from fake_endpoint import Fake
from replay_cases import reply_of
from roomkit import AIChannel, ChannelCategory, DiscordChannel, RoomKit, TextContent
from roomkit.models.framework_event import FrameworkEvent
from roomkit.providers.ai import MockAIProvider
from roomkit.telemetry import MockTelemetryProvider
from roomkit_providers.discord import bot

TOKEN = "placeholder-not-a-key"
# The Discord channel the room answers in: ``general`` of the fixture's guild.
GENERAL = "1300000000000000111"
ANSWER = "Your order has shipped."


def case_of(cases: dict, name: str) -> dict:
    return next(case for case in cases["cases"] if case["name"] == name)


class KitTests(unittest.IsolatedAsyncioTestCase):
    # A message posted in Discord reaches the room bound to its channel, the
    # room's agent answers, and the answer is posted back in that channel by
    # the bot: one request to Discord's REST API, its send measured on the
    # kit's telemetry.
    async def test_a_message_reaches_its_room_and_the_answer_goes_out(self) -> None:
        inbound, sends = fixture("inbound"), fixture()
        message = case_of(inbound, "a_text_in_a_guild")
        posted = case_of(sends, "a_text")
        telemetry = MockTelemetryProvider()
        kit = RoomKit(telemetry=telemetry)
        connected = asyncio.Event()

        @kit.on("source_connected")
        async def on_connected(event: FrameworkEvent) -> None:
            connected.set()

        async with (
            Fake() as rest,
            GatewayFake(inbound["session"], message["config"]["gateway"]) as gateway_fake,
        ):
            gateway, provider, _ = driven(
                bot.DiscordConfig(bot_token=TOKEN), gateway_fake.url, rest.port
            )
            kit.register_channel(DiscordChannel("discord", provider=provider))
            kit.register_channel(AIChannel("assistant", provider=MockAIProvider([ANSWER])))
            await kit.create_room(room_id="support")
            await kit.attach_channel("support", "discord", metadata={"discord_channel_id": GENERAL})
            await kit.attach_channel("support", "assistant", category=ChannelCategory.INTELLIGENCE)
            rest.answer(reply_of(posted["exchanges"][0]["response"]))
            try:
                await kit.attach_source("discord", gateway, auto_restart=False)
                await asyncio.wait_for(connected.wait(), DEADLINE)
                posting = asyncio.ensure_future(rest.received())
                await gateway_fake.dispatch(message["request"]["frame"])
                await asyncio.wait_for(posting, DEADLINE)
                await rest.served()
            finally:
                # The kit's close waits for its deliveries to end.
                await kit.close()
            events = await kit.store.list_events("support")

        texts = [
            (event.source.channel_id, event.content.body)
            for event in events
            if isinstance(event.content, TextContent)
        ]
        self.assertEqual(texts, [("discord", "Hello, is my order shipped?"), ("assistant", ANSWER)])
        (request,) = rest.seen
        self.assertEqual((request.method, request.target), ("POST", posted_target(posted)))
        self.assertEqual(json.loads(request.body)["content"], ANSWER)
        measured = [metric for metric in telemetry.metrics if metric["name"] == SEND_MS]
        self.assertEqual(len(measured), 1)
        self.assertEqual(gateway.status.value, "stopped")


SEND_MS = "roomkit.delivery.send_ms"


def posted_target(case: dict) -> str:
    """The path of the request `case` posted, as the fake sees it."""
    url = case["exchanges"][0]["request"]["url"]
    return url.removeprefix("https://discord.com")


if __name__ == "__main__":
    unittest.main()
