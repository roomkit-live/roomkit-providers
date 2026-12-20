"""Telegram's Bot API provider.

    from roomkit.channels import TelegramChannel
    from roomkit_providers.telegram.botapi import TelegramBot, TelegramConfig

    config = TelegramConfig(bot_token=..., webhook_secret=...)
    channel = TelegramChannel("telegram", provider=TelegramBot(config))

``TelegramBot`` is a RoomKit ``TelegramProvider``: it takes the place of
RoomKit's own ``TelegramBotProvider``, its Markdown rendered as Telegram
shows it. ``TelegramBotAPI`` is the Bot API's methods alone, as RoomKit's
class of the same name. The readers of what a webhook brings are RoomKit's
functions of the same names.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import (
    Api,
    Provider,
    callback_reader,
    entity_reader,
    mention_reader,
    message_reader,
    update_reader,
    webhook_reader,
)

__all__ = [
    "TelegramBot",
    "TelegramBotAPI",
    "TelegramConfig",
    "entity_text",
    "mentions_bot",
    "parse_telegram_callback",
    "parse_telegram_message",
    "parse_telegram_update",
    "parse_telegram_webhook",
]


class TelegramConfig(
    Config,
    vendor="botapi",
    stands_for="roomkit.providers.telegram.TelegramConfig",
    rewritten=("api_base_url",),
    urls=("api_base_url",),
    key="bot_token",
):
    """What a Telegram Bot API provider is configured with: RoomKit's
    ``TelegramConfig``.

    Attributes:
        bot_token: The bot's token, in every request's path.
        webhook_secret: The secret Telegram echoes in a webhook's
            ``X-Telegram-Bot-Api-Secret-Token``; without one, the check
            raises ``ValueError`` until a webhook is registered with one.
        timeout: The time, in seconds, an answer may take.
        connect_timeout: The time, in seconds, a connection may take.
        rich_messages: Whether a text is sent as Bot API 10.1 Rich
            Messages first, and with entities where it converts to none or
            the first one is refused.
        api_base_url: The Bot API's server, without its trailing slashes;
            another one (a self-hosted Bot API server, a local fake) must be
            HTTPS, or HTTP on this machine only: the token rides every
            request.

    ``repr`` never shows the token or the secret.
    """

    bot_token: SecretStr
    webhook_secret: SecretStr | None = None
    timeout: float = 30.0
    connect_timeout: float = 5.0
    rich_messages: bool = False
    api_base_url: str = "https://api.telegram.org"


if TYPE_CHECKING:
    from roomkit.providers.telegram import TelegramConfig as RoomKitTelegramConfig

    _Accepted = TelegramConfig | RoomKitTelegramConfig
else:
    _Accepted = TelegramConfig


class TelegramBot(Provider[_Accepted], config=TelegramConfig):
    """Telegram's Bot API, as a RoomKit Telegram provider: a text's Markdown
    rendered as Telegram shows it and split under its limit, a long code
    block sent as a document, a rich message's buttons as an inline
    keyboard, a media, a location, a video, an audio by its own method; a
    refusal a failed result as RoomKit's reads it; the Bot API's other
    methods, as RoomKit's ``TelegramBotProvider`` has them. Its
    ``verify_signature`` compares a webhook's
    ``X-Telegram-Bot-Api-Secret-Token`` with the secret.

    ``config`` is this module's ``TelegramConfig``, or RoomKit's own, for a
    host that moves from RoomKit's ``TelegramBotProvider``. It is read
    once, when the provider is built.
    """


class TelegramBotAPI(Api, config=TelegramConfig):
    """The Telegram Bot API's methods alone, no RoomKit provider: RoomKit's
    ``TelegramBotAPI``."""


parse_telegram_webhook = webhook_reader("botapi", "message")
parse_telegram_message = message_reader("botapi")
parse_telegram_update = update_reader("botapi")
parse_telegram_callback = callback_reader("botapi")
entity_text = entity_reader("botapi")
mentions_bot = mention_reader("botapi")
