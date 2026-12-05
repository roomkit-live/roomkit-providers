"""A RoomKit kit over the package's Telegram and Teams providers, as an
integrator wires RoomKit's own: the provider given to RoomKit's
``TelegramChannel`` or ``TeamsChannel``, its requests sent to a local fake
of the platform. A message the room sends is then edited and deleted by the
id the platform gave it (RFC §6.6): the provider says it changes a message
by the platform's ids, so RoomKit's channel declares edits and deletes, and
the kit hands the provider the change with the ids its delivery kept.

Python: ``tests/test_providers/test_telegram_bot.py::TestTelegramChanges``
and ``tests/test_teams.py::TestBotFrameworkChanges`` (RMK-2456)."""

from __future__ import annotations

import json
import unittest
from typing import Any

from fake_endpoint import Fake, Whole
from roomkit import RoomKit, TeamsChannel, TelegramChannel
from roomkit.channels import WebSocketChannel
from roomkit.channels.transport import TransportChannel
from roomkit.models.event import DeleteContent, EditContent, EventType, TextContent
from roomkit_providers import _native
from roomkit_providers.teams.botframework import BotFrameworkTeams, TeamsConfig
from roomkit_providers.telegram import botapi
from sms_replay import secrets_of

JSON = {"content-type": "application/json"}
CONVERSATION = "19:general@thread.tacv2"
# The message the bot received in the conversation, whose reference it keeps.
RECEIVED = {
    "type": "message",
    "id": "1700000000001",
    "channelId": "msteams",
    "serviceUrl": "https://smba.trafficmanager.net/amer/",
    "from": {"id": "29:alice", "name": "Alice"},
    "conversation": {"id": CONVERSATION, "conversationType": "channel"},
    "recipient": {"id": "28:bot", "name": "Bot"},
    "text": "hello",
}


def answer(body: Any) -> Whole:
    return Whole(200, JSON, json.dumps(body).encode())


async def edited_then_deleted(channel: TransportChannel, recipient: str) -> None:
    """A kit whose room delivers what ``app`` sends to ``recipient`` through
    ``channel``: a message sent in it, then edited, then deleted."""
    kit = RoomKit()
    kit.register_channel(WebSocketChannel("app"))
    kit.register_channel(channel)
    await kit.create_room(room_id="r1")
    await kit.attach_channel("r1", "app")
    await kit.attach_channel("r1", channel.channel_id, metadata={channel.recipient_key: recipient})
    hello = await kit.send_event("r1", "app", TextContent(body="Hello"), participant_id="u1")
    fixed = EditContent(target_event_id=hello.id, new_content=TextContent(body="Hello, fixed"))
    await kit.send_event("r1", "app", fixed, event_type=EventType.EDIT, participant_id="u1")
    gone = DeleteContent(target_event_id=hello.id)
    await kit.send_event("r1", "app", gone, event_type=EventType.DELETE, participant_id="u1")
    await kit.close()


class AChangeByThePlatformsIdTests(unittest.IsolatedAsyncioTestCase):
    async def test_telegram(self) -> None:
        provider = botapi.TelegramBot(botapi.TelegramConfig(bot_token="placeholder-not-a-key"))
        built = provider._config
        sent = {"message_id": 70, "date": 1, "chat": {"id": 9}}
        async with Fake() as fake:
            provider._native = _native._telegram_replaying(
                "botapi", built.model_dump_json(), secrets_of(built), "127.0.0.1", fake.port
            )
            fake.answer(*(answer({"ok": True, "result": result}) for result in (sent, sent, True)))
            await edited_then_deleted(TelegramChannel("telegram", provider=provider), "9")
        asked = [(seen.target.rsplit("/", 1)[-1], json.loads(seen.body)) for seen in fake.seen]
        self.assertEqual(
            asked,
            [
                ("sendMessage", {"chat_id": "9", "text": "Hello"}),
                ("editMessageText", {"chat_id": "9", "message_id": 70, "text": "Hello, fixed"}),
                ("deleteMessage", {"chat_id": "9", "message_id": 70}),
            ],
        )

    async def test_teams(self) -> None:
        provider = BotFrameworkTeams(TeamsConfig(app_id="app-1", app_password="placeholder"))
        await provider.save_conversation_reference(RECEIVED)
        built = provider._config
        configuration = {
            "token_endpoint": "https://login.microsoftonline.com/t/oauth2/v2.0/token",
            "authorization_endpoint": "https://login.microsoftonline.com/t/oauth2/v2.0/authorize",
        }
        async with Fake() as fake:
            provider._native = _native._teams_replaying(
                "botframework",
                built.model_dump_json(),
                secrets_of(built),
                "127.0.0.1",
                fake.port,
                0.0,
            )
            fake.answer(
                answer(configuration),
                answer({"access_token": "bot-token", "expires_in": 3599}),
                answer({"id": "1700000000099"}),
                answer({"id": "1700000000099"}),
                Whole(200, {}, b""),
            )
            await edited_then_deleted(TeamsChannel("teams", provider=provider), CONVERSATION)
        activities = "/amer/v3/conversations/19%3Ageneral%40thread.tacv2/activities/"
        asked = [
            (seen.method, seen.target.removeprefix(activities), json.loads(seen.body or b"{}"))
            for seen in fake.seen[2:]
        ]
        self.assertEqual(
            [(method, target, body.get("text")) for method, target, body in asked],
            [
                ("POST", asked[0][1], "Hello"),
                ("PUT", "1700000000099", "Hello, fixed"),
                ("DELETE", "1700000000099", None),
            ],
        )


if __name__ == "__main__":
    unittest.main()
