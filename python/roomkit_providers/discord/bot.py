"""Discord's bot: its gateway and its provider.

    from roomkit import RoomKit
    from roomkit.channels import DiscordChannel
    from roomkit_providers.discord.bot import DiscordBot, DiscordConfig, DiscordGateway

    gateway = DiscordGateway(DiscordConfig(bot_token=...), channel_id="discord")
    kit.register_channel(DiscordChannel("discord", provider=DiscordBot(gateway)))
    await kit.attach_source("discord", gateway)

``DiscordGateway`` is a RoomKit source: it takes the place of RoomKit's
``DiscordGatewaySource``, with the same arguments. ``DiscordBot`` is a
RoomKit ``DiscordProvider`` built over it: it takes the place of RoomKit's
``DiscordBotProvider``. The readers of a message are RoomKit's functions of
the same names.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import Gateway, Provider, message_reader, parser_reader

__all__ = [
    "DiscordBot",
    "DiscordConfig",
    "DiscordGateway",
    "default_message_parser",
    "parse_discord_message",
]


class DiscordConfig(
    Config, vendor="bot", stands_for="roomkit.providers.discord.DiscordConfig", key="bot_token"
):
    """What a Discord bot and its gateway are configured with: RoomKit's
    ``DiscordConfig``.

    Attributes:
        bot_token: The bot's token, which the gateway identifies with and
            every request carries.
        intents_message_content: Whether the gateway asks Discord for the
            text of the messages it reads: the privileged ``MESSAGE_CONTENT``
            intent, which the bot's application must be granted.
        ignore_bots: Whether the messages of other bots are left out. The
            bot's own messages always are.

    ``repr`` never shows the token.
    """

    bot_token: SecretStr
    intents_message_content: bool = True
    ignore_bots: bool = True


if TYPE_CHECKING:
    from roomkit.providers.discord import DiscordConfig as RoomKitDiscordConfig

    _Accepted = DiscordConfig | RoomKitDiscordConfig
else:
    _Accepted = DiscordConfig


class DiscordGateway(Gateway[_Accepted], config=DiscordConfig):
    """Discord's gateway, as a RoomKit source: RoomKit's
    ``DiscordGatewaySource``. Started by the kit (``attach_source``), it
    connects as the bot, emits each message it reads, read as RoomKit's
    ``parse_discord_message`` reads it or by the ``parser`` it is given, and
    hands each reaction added or removed to ``on_event``, until it is
    stopped or Discord closes the connection for good, which it raises.

    ``config`` is this module's ``DiscordConfig``, or RoomKit's own, for a
    host that moves from RoomKit's source. It is read once, when the
    gateway is built. No ``discord.Client`` is held: a ``parser`` is handed
    the package's ``DiscordMessage``, which carries what RoomKit's parser
    reads of discord.py's message.
    """


class DiscordBot(Provider[DiscordGateway], config=DiscordConfig):
    """Discord's bot, as a RoomKit Discord provider: RoomKit's
    ``DiscordBotProvider``. It sends while its gateway is connected: a text,
    a rich message as an embed, a media by its URL or as a file, a reply
    with its reference; a refusal a failed result as RoomKit's reads it. Its
    ``send_reaction`` adds a reaction to a message.

    ``source`` is this module's ``DiscordGateway``, which it sends beside.
    """


parse_discord_message = message_reader("bot")
default_message_parser = parser_reader("bot")
