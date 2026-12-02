"""The inbound cases ``generate_discord_cases.py`` runs on RoomKit's Python
``DiscordGatewaySource``: a dispatch of Discord's gateway sent to a
connected source, and what the source makes of it.

- MESSAGE_CREATE: the message its default parser (``parse_discord_message``)
  emits, by what the message holds (a text, its author's names, an
  attachment or several, a reply, a forward), where it was written (a guild
  channel the cache holds, one it does not, a direct message), and the
  messages it drops (the bot's own, another bot's under ``ignore_bots``, one
  of no text and no attachment);
- MESSAGE_REACTION_ADD and MESSAGE_REACTION_REMOVE: the dict handed
  ``on_event``, by the emoji (a character, a custom one, an animated one, a
  deleted one) and where the reaction was made.

A request is the dispatch's event (``t``) and payload (``d``), and the
source's channel; the fake gateway numbers the frame as it sends it.
"""

from __future__ import annotations

from typing import Any

from discord_cases import CONFIG, DM, EARLIER, EMOJI, PERSON_AUTHOR, UNCACHED
from discord_objects import (
    BOT,
    GENERAL,
    GUILD,
    OTHER_BOT,
    PERSON,
    attachment,
    member,
    message,
    user,
)
from wire_capture import Case, annotate, registrar

CASES: list[Case] = []
case = registrar(CASES)

CALL = "gateway_dispatch"
CHANNEL = "discord"
BOTS_KEPT: dict[str, Any] = {**CONFIG, "ignore_bots": False}

BOT_AUTHOR = user(BOT, "roomkit-bot", bot=True)
OTHER_BOT_AUTHOR = user(OTHER_BOT, "helper-bot", "Helper", bot=True)
NO_DISPLAY_NAME = user("1300000000000000501", "bob")

# The ids of the messages the gateway sends.
FIRST = 1300000000000003001


def dispatched(event: str, data: dict[str, Any]) -> dict[str, Any]:
    return {"frame": {"t": event, "d": data}, "channel_id": CHANNEL}


def guild_message(
    at: int, content: str, author: dict[str, Any] = PERSON_AUTHOR, **more: Any
) -> dict[str, Any]:
    """A MESSAGE_CREATE in the guild's general channel: the message, its
    guild, and its author's member, ``nick`` among ``more``."""
    nick = more.pop("nick", None)
    data = message(str(FIRST + at), more.pop("channel_id", GENERAL), author, content, **more)
    data.update({"nonce": str(FIRST + 100 + at), "guild_id": GUILD, "member": member(None, nick)})
    return dispatched("MESSAGE_CREATE", data)


def read(name: str, kinds: str, request: dict[str, Any], config: dict[str, Any] = CONFIG) -> None:
    case(name, kinds, CALL, config, request)


PICTURE = attachment("1300000000000004001", "photo.png", "image/png", 48213)
RECEIPT = attachment("1300000000000004002", "receipt.pdf", "application/pdf", 10240)
NO_TYPE = attachment("1300000000000004003", "notes", None, 12)

# -- A message ---------------------------------------------------------------------------------

TEXT = "inbound message"
read("a_text_in_a_guild", TEXT, guild_message(1, "Hello, is my order shipped?"))
read("a_member_with_a_nickname", TEXT, guild_message(2, "Hello", nick="Ali"))
read("an_author_with_no_display_name", TEXT, guild_message(3, "Hello", NO_DISPLAY_NAME))
read(
    "a_text_that_mentions_the_bot",
    TEXT,
    guild_message(4, f"<@{BOT}> where is my order?", mentions=[{**BOT_AUTHOR, "member": member()}]),
)
read("a_text_beyond_ascii", TEXT, guild_message(5, "Où est ma commande ? ✓ 📦"))
read(
    "a_direct_message",
    TEXT,
    dispatched("MESSAGE_CREATE", message(str(FIRST + 6), DM, PERSON_AUTHOR, "Hello in private")),
)
read(
    "a_channel_the_cache_does_not_hold",
    TEXT,
    guild_message(7, "Hello from elsewhere", channel_id=UNCACHED),
)

ATTACHED = "inbound attachment"
read("a_picture_and_its_text", ATTACHED, guild_message(10, "Here it is", attachments=[PICTURE]))
read("a_picture_alone", ATTACHED, guild_message(11, "", attachments=[PICTURE]))
read(
    "two_attachments",
    ATTACHED,
    guild_message(12, "Both files", attachments=[PICTURE, RECEIPT]),
)
read("an_attachment_of_no_type", ATTACHED, guild_message(13, "", attachments=[NO_TYPE]))

REPLY = "inbound reply"
EARLIER_MESSAGE = {
    **message(EARLIER, GENERAL, BOT_AUTHOR, "Your order has shipped."),
    "guild_id": GUILD,
}
read(
    "a_reply",
    REPLY,
    guild_message(
        20,
        "Thanks!",
        type=19,
        message_reference={
            "type": 0,
            "channel_id": GENERAL,
            "message_id": EARLIER,
            "guild_id": GUILD,
        },
        referenced_message=EARLIER_MESSAGE,
    ),
)
read(
    "a_forwarded_message",
    REPLY,
    guild_message(
        21,
        "",
        message_reference={
            "type": 1,
            "channel_id": GENERAL,
            "message_id": EARLIER,
            "guild_id": GUILD,
        },
        message_snapshots=[
            {
                "message": {
                    "type": 0,
                    "content": "Your order has shipped.",
                    "embeds": [],
                    "attachments": [],
                    "timestamp": "2026-01-01T00:00:00.000000+00:00",
                    "edited_timestamp": None,
                    "flags": 0,
                    "mentions": [],
                    "mention_roles": [],
                    "components": [],
                }
            }
        ],
    ),
)

DROPPED = "inbound dropped"
read("another_bot_s_message", DROPPED, guild_message(30, "I am a bot", OTHER_BOT_AUTHOR))
read("the_bot_s_own_message", DROPPED, guild_message(31, "Your order has shipped.", BOT_AUTHOR))
read(
    "a_sticker_alone",
    DROPPED,
    guild_message(
        32,
        "",
        sticker_items=[{"id": "1300000000000005001", "name": "wave", "format_type": 1}],
    ),
)
read(
    "another_bot_s_message_with_bots_kept",
    DROPPED,
    guild_message(33, "I am a bot", OTHER_BOT_AUTHOR),
    BOTS_KEPT,
)
read(
    "the_bot_s_own_message_with_bots_kept",
    DROPPED,
    guild_message(34, "Your order has shipped.", BOT_AUTHOR),
    BOTS_KEPT,
)

# -- A reaction --------------------------------------------------------------------------------

REACTED = "inbound reaction"
UNICODE = {"id": None, "name": "👍"}
CUSTOM = {"id": EMOJI, "name": "party", "animated": False}


def reaction_added(
    emoji: dict[str, Any], who: str = PERSON, in_guild: bool = True
) -> dict[str, Any]:
    data: dict[str, Any] = {
        "user_id": who,
        "type": 0,
        "message_id": EARLIER,
        "message_author_id": BOT,
        "emoji": emoji,
        "channel_id": GENERAL if in_guild else DM,
        "burst": False,
        "burst_colors": [],
    }
    if in_guild:
        data.update({"guild_id": GUILD, "member": member(user(who, "alice", "Alice"))})
    return dispatched("MESSAGE_REACTION_ADD", data)


def reaction_removed(emoji: dict[str, Any]) -> dict[str, Any]:
    data = {
        "user_id": PERSON,
        "type": 0,
        "message_id": EARLIER,
        "emoji": emoji,
        "channel_id": GENERAL,
        "burst": False,
        "guild_id": GUILD,
    }
    return dispatched("MESSAGE_REACTION_REMOVE", data)


read("a_reaction_added", REACTED, reaction_added(UNICODE))
read("a_custom_emoji_added", REACTED, reaction_added(CUSTOM))
read("an_animated_emoji_added", REACTED, reaction_added({**CUSTOM, "animated": True}))
read("a_reaction_in_a_direct_message", REACTED, reaction_added(UNICODE, in_guild=False))
read("the_bot_s_own_reaction", REACTED, reaction_added(UNICODE, BOT))
read("a_reaction_removed", REACTED, reaction_removed(UNICODE))
read("a_deleted_emoji_removed", REACTED, reaction_removed({"id": EMOJI, "name": None}))

annotate(
    CASES,
    "questioned",
    {
        "a_forwarded_message": (
            "A difference to decide: a forwarded message, whose text Discord carries in "
            "message_snapshots, has no content of its own and is dropped as empty."
        ),
        "the_bot_s_own_reaction": (
            "A difference to decide: the bot's own reaction is handed on_event, where the "
            "bot's own message is dropped to avoid an echo."
        ),
    },
)
