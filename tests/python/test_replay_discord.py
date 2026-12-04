"""The recorded Discord cases replayed through the package's gateway and bot.

Each case of ``python_discord_cases.json``, captured on RoomKit's own
``DiscordBotProvider`` beside its ``DiscordGatewaySource``, is asked of the
package's bot as RoomKit's ``DiscordChannel`` asks it, its gateway connected
to a local fake of Discord's gateway: the requests sent, the waits taken,
the result or the error given and the measures written are Python's, as the
Rust replay finds them, and no text shows the token. Every case given
otherwise is named, with the start of each difference, as the Rust replay
names it. Each case of ``python_discord_inbound_cases.json`` is a dispatch
the package's gateway reads: the messages it emits and the reactions it
hands ``on_event`` are Python's, read by RoomKit's default parser on the
native gateway, or by a parser of the host's, handed the package's message.
"""

from __future__ import annotations

import asyncio
import unittest
from types import SimpleNamespace
from typing import Any

from discord_gateway import DEADLINE, GatewayFake
from discord_replay import (
    driven,
    event_of,
    every_dispatch,
    every_send,
    fixture,
    named_nonces,
    reset_as_on,
    started,
)
from fake_endpoint import Fake, Seen
from pydantic import ValidationError
from roomkit.models.delivery import InboundMessage
from roomkit.models.event import TextContent
from roomkit.providers.ai import ProviderError
from roomkit.providers.discord import DiscordConfig as RoomKitDiscordConfig
from roomkit.sources.base import SourceStatus
from roomkit.sources.discord import parse_discord_message as roomkit_parse_discord_message
from roomkit_providers.discord import (
    DiscordMessage,
    MessageAttachment,
    MessageAuthor,
    MessageChannel,
    MessageGuild,
    MessageReference,
    bot,
)

TOKEN = "placeholder-not-a-key"


class EveryCallReplaysAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_bot(self) -> None:
        counts, wrong = await every_send()
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 115, "named": 10})

    def test_a_reset_is_replayed_in_the_host_s_words(self) -> None:
        captured = '{"error": "[Errno 104] Connection reset by peer", "note": "errno 104"}'
        on_macos = reset_as_on(captured, "[Errno 54] Connection reset by peer")
        expected = '{"error": "[Errno 54] Connection reset by peer", "note": "errno 104"}'
        self.assertEqual(on_macos, expected)


class NoncesAreNamedPerMessage(unittest.TestCase):
    """A nonce is named where it is the message's, as the Rust replay names
    it: the one a message is sent again with, and a composite's next part's,
    drawn anew once Discord took the first; never that of a message taken,
    which Discord would answer with that message."""

    @staticmethod
    def sent(nonce: str) -> Seen:
        body = b'{"content":"x","nonce":"%s","enforce_nonce":true}' % nonce.encode()
        return Seen("POST", "/api/v10/channels/1/messages", {}, [], body)

    def named(self, nonces: list[str], statuses: list[int | None]) -> list[bool]:
        seen = named_nonces([self.sent(nonce) for nonce in nonces], statuses)
        return [b'"nonce":"<nonce>"' in request.body for request in seen]

    def test_a_message_sent_again_keeps_its_nonce(self) -> None:
        self.assertEqual(self.named(["11", "11"], [500, 200]), [True, True])

    def test_a_composite_s_next_part_draws_its_own(self) -> None:
        self.assertEqual(self.named(["11", "22"], [200, 200]), [True, True])

    def test_the_nonce_of_a_message_taken_is_not_named(self) -> None:
        self.assertEqual(self.named(["11", "11"], [200, 200]), [True, False])

    def test_another_nonce_for_a_message_sent_again_is_not_named(self) -> None:
        self.assertEqual(self.named(["11", "22"], [500, 200]), [True, False])


class EveryDispatchIsReadAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_the_default_parser(self) -> None:
        counts, wrong = await every_dispatch()
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 26})

    # A host's parser is handed the package's message: the package's
    # default parser reads it as RoomKit's reads discord.py's, and so does
    # RoomKit's own function, which reads it by its attributes.
    async def test_a_host_s_parser(self) -> None:
        handed: list[Any] = []

        def parser_of(channel_id: str, ignore_bots: bool) -> Any:
            def parser(message: Any, bot_user_id: int | None) -> InboundMessage | None:
                handed.append((message, bot_user_id))
                return roomkit_parse_discord_message(
                    message, channel_id, bot_user_id=bot_user_id, ignore_bots=ignore_bots
                )

            return parser

        counts, wrong = await every_dispatch(parser_of)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 26})
        # Every message the gateway read, the bot's own among them.
        self.assertEqual(len(handed), 18)
        self.assertTrue(all(isinstance(message, DiscordMessage) for message, _ in handed))
        # Its ids are integers, as discord.py's are.
        ids = [(message.id, message.author.id, message.channel.id) for message, _ in handed]
        self.assertTrue(all(isinstance(id_, int) for held in ids for id_ in held), ids)
        self.assertEqual({user for _, user in handed}, {1300000000000000001})

        counts, wrong = await every_dispatch(
            lambda channel_id, ignore_bots: bot.default_message_parser(
                channel_id, ignore_bots=ignore_bots
            )
        )
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 26})

    # What a host's parser gives is emitted, whatever it reads.
    async def test_what_a_host_s_parser_gives_is_emitted(self) -> None:
        inbound = fixture("inbound")
        case = next(case for case in inbound["cases"] if case["name"] == "a_text_in_a_guild")
        emitted: list[InboundMessage] = []
        arrived = asyncio.Event()

        def parser(message: DiscordMessage, bot_user_id: int | None) -> InboundMessage:
            return InboundMessage(
                channel_id="discord",
                sender_id=str(message.author.id),
                content=TextContent(body=f"{message.channel.name}: {message.content}"),
            )

        async def emit(message: InboundMessage) -> None:
            emitted.append(message)
            arrived.set()

        built = bot.DiscordConfig(bot_token=TOKEN)
        async with (
            Fake() as rest,
            GatewayFake(inbound["session"], case["config"]["gateway"]) as fake,
        ):
            gateway, _, _ = driven(built, fake.url, rest.port, parser=parser)
            running = await started(gateway, emit, fake)
            await fake.dispatch(case["request"]["frame"])
            await asyncio.wait_for(arrived.wait(), DEADLINE)
            await gateway.stop()
            await asyncio.wait_for(running, DEADLINE)
        self.assertEqual(emitted[0].content.body, "general: Hello, is my order shipped?")
        self.assertEqual(emitted[0].sender_id, "1300000000000000500")


class ReaderTests(unittest.TestCase):
    # Called directly, the reader refuses the first attachment's URL as
    # RoomKit's model refuses it, and reads one it takes as RoomKit's does.
    def test_the_first_attachment_is_refused_as_roomkit_refuses_it(self) -> None:
        def message(url: str) -> DiscordMessage:
            return DiscordMessage(
                id=1,
                content="caption",
                author=MessageAuthor(id=5, name="alice", display_name="Alice", bot=False),
                channel=MessageChannel(id=7, name="general"),
                guild=MessageGuild(id=9),
                attachments=[MessageAttachment(url, "image/png", "a.png", 3)],
                reference=None,
            )

        for read in (roomkit_parse_discord_message, bot.parse_discord_message):
            with self.subTest(read=read.__module__), self.assertRaises(ValidationError):
                read(message("file:///etc/passwd"), "discord")
        taken = message("https://cdn.discordapp.com/a.png")
        self.assertEqual(
            bot.parse_discord_message(taken, "discord"),
            roomkit_parse_discord_message(taken, "discord"),
        )

    # discord.py's objects that have an id are equal by it, and hashed by
    # it: the package's are too.
    def test_a_message_and_its_parts_are_equal_by_id(self) -> None:
        def message(id_: int, content: str) -> DiscordMessage:
            return DiscordMessage(
                id=id_,
                content=content,
                author=MessageAuthor(id=id_, name=content, display_name=content, bot=False),
                channel=MessageChannel(id=id_, name=content),
                guild=MessageGuild(id=id_),
                attachments=[],
                reference=None,
            )

        first, again, other = message(1 << 22, "a"), message(1 << 22, "b"), message(2 << 22, "a")
        for part in ("author", "channel", "guild", None):
            held = (
                (first, again, other)
                if part is None
                else (getattr(first, part), getattr(again, part), getattr(other, part))
            )
            with self.subTest(part=part):
                self.assertEqual(held[0], held[1])
                self.assertNotEqual(held[0], held[2])
                self.assertEqual(len({*held}), 2)
                self.assertEqual(hash(held[0]), 1)
        self.assertNotEqual(first, first.author)

    # An object that carries discord.py's attributes is read as RoomKit's
    # function reads it, where RoomKit reads a value of any type: a size
    # pydantic reads as an integer, a reference that names no message, or
    # one whose id is a text of zeros.
    def test_a_duck_message_is_read_as_roomkit_reads_it(self) -> None:
        def duck(size: Any, reference: Any) -> SimpleNamespace:
            return SimpleNamespace(
                id=1,
                content="caption",
                author=SimpleNamespace(id=5, name="alice", display_name=None, bot=False),
                channel=SimpleNamespace(id=7, name="general"),
                guild=None,
                attachments=[
                    SimpleNamespace(url="https://cdn/a.png", content_type=None, size=size),
                    SimpleNamespace(url="https://cdn/b.png", size="many"),
                ],
                reference=reference,
            )

        for size, reference in (
            (3.0, None),
            (True, SimpleNamespace(message_id=None)),
            ("4", SimpleNamespace(message_id=0)),
            (None, MessageReference(message_id=9)),
            # A text answers its message, zeros as any other.
            (None, SimpleNamespace(message_id="0")),
            (None, SimpleNamespace(message_id="00")),
        ):
            message = duck(size, reference)
            with self.subTest(size=size, reference=reference):
                self.assertEqual(
                    bot.parse_discord_message(message, "discord"),
                    roomkit_parse_discord_message(message, "discord"),
                )

    # A name that is no text is read as its text, where RoomKit keeps it as
    # it is: the native reader holds a name as text. None is read as "".
    def test_a_name_that_is_no_text_is_read_as_its_text(self) -> None:
        message = SimpleNamespace(
            id=1,
            content="hello",
            author=SimpleNamespace(id=5, name=42, bot=False),
            channel=SimpleNamespace(id=7, name=None),
            attachments=[],
        )
        read = bot.parse_discord_message(message, "discord")
        self.assertIsNotNone(read)
        assert read is not None
        self.assertEqual(read.metadata["author_name"], "42")
        self.assertEqual(read.metadata["channel_name"], "")
        roomkit = roomkit_parse_discord_message(message, "discord")
        assert roomkit is not None
        self.assertEqual(roomkit.metadata["author_name"], 42)


class ConfigurationTests(unittest.IsolatedAsyncioTestCase):
    # RoomKit's own configuration builds the same gateway and bot as the
    # package's, for a host that moves from RoomKit's source.
    async def test_roomkit_s_configuration_builds_the_gateway(self) -> None:
        gateway = bot.DiscordGateway(RoomKitDiscordConfig(bot_token=TOKEN), "discord-main")
        provider = bot.DiscordBot(gateway)
        self.assertEqual(gateway.name, "discord:discord-main")
        self.assertEqual(gateway.status, SourceStatus.STOPPED)
        self.assertEqual(provider.name, "discord")
        sends = fixture()
        case = next(case for case in sends["cases"] if case["name"] == "a_source_never_started")
        result = await provider.send(event_of(case["request"]["content"], None), "1")
        self.assertEqual(result.model_dump(mode="json"), case["expected"]["result"])
        await provider.close()

    # The bot is built over the package's gateway alone.
    def test_the_bot_takes_the_package_s_gateway(self) -> None:
        with self.assertRaises(TypeError):
            bot.DiscordBot(object())  # type: ignore[arg-type]

    # No repr, no str shows the token.
    def test_no_text_shows_the_token(self) -> None:
        config = bot.DiscordConfig(bot_token=TOKEN)
        gateway = bot.DiscordGateway(config)
        provider = bot.DiscordBot(gateway)
        for shown in (config, gateway, provider, gateway._native, provider._native):
            self.assertNotIn(TOKEN, repr(shown))
            self.assertNotIn(TOKEN, str(shown))


class GatewayRefusedTests(unittest.IsolatedAsyncioTestCase):
    # Discord closing the connection for good (a token it refuses) ends the
    # start in RoomKit's ProviderError, the source in error with Discord's
    # code and reason, as RoomKit's source sets its status to the error.
    async def test_a_refused_token_raises_from_start(self) -> None:
        sends = fixture()
        emitted: list[InboundMessage] = []

        async def emit(message: InboundMessage) -> None:
            emitted.append(message)

        built = bot.DiscordConfig(bot_token=TOKEN)
        async with Fake() as rest, GatewayFake(sends["session"], {"ready": False}) as fake:
            gateway, _, _ = driven(built, fake.url, rest.port)
            running = await started(gateway, emit, fake)
            await fake.close(4004, "Authentication failed.")
            with self.assertRaises(ProviderError) as raised:
                await asyncio.wait_for(running, DEADLINE)
        said = "Discord closed the gateway's connection: 4004 Authentication failed."
        self.assertEqual(str(raised.exception), said)
        self.assertEqual(gateway.status, SourceStatus.ERROR)
        self.assertEqual((await gateway.healthcheck()).error, said)
        self.assertNotIn(TOKEN, repr(raised.exception))
        self.assertEqual(emitted, [])


if __name__ == "__main__":
    unittest.main()
