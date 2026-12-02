"""A Discord message as the package hands it to a host's own parser, and
as the native reader takes one.

A host's own parser is handed a ``DiscordMessage``: the attributes of
discord.py's message RoomKit's parser reads, each as discord.py holds it.
The readers of a vendor's messages (``_provider``) read any object that
carries those attributes, as RoomKit's functions of the same names read
one: what they hand the native reader is written here.
"""

from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from typing import Any

from roomkit.models.delivery import InboundMessage
from roomkit.models.event import MediaContent

# A parser of a message: the message and the bot's own user id, as
# RoomKit's source hands them; None to leave the message out.
DiscordMessageParser = Callable[[Any, int | None], InboundMessage | None]


@dataclass(frozen=True)
class MessageAuthor:
    """Who wrote a message: discord.py's ``message.author``."""

    id: int | None
    name: str
    # The member's nickname in a guild, else the user's global name, else
    # the user's name.
    display_name: str
    bot: bool


@dataclass(frozen=True)
class MessageChannel:
    """The channel a message was posted in: discord.py's
    ``message.channel``. A direct message's has no name: ``""``."""

    id: int
    name: str


@dataclass(frozen=True)
class MessageGuild:
    """The guild a message was posted in: discord.py's ``message.guild``."""

    id: int


@dataclass(frozen=True)
class MessageAttachment:
    """An attachment of a message: one of discord.py's
    ``message.attachments``."""

    url: str
    content_type: str | None
    filename: str | None
    size: int | None


@dataclass(frozen=True)
class MessageReference:
    """What a message answers: discord.py's ``message.reference``."""

    message_id: int | None


@dataclass(frozen=True)
class DiscordMessage:
    """A Discord message as RoomKit's ``parse_discord_message`` reads it:
    the attributes of discord.py's ``Message`` it reads, each as discord.py
    holds it, its ids integers. What a gateway's ``parser`` is handed."""

    id: int
    content: str
    author: MessageAuthor
    channel: MessageChannel
    # None in a direct message.
    guild: MessageGuild | None
    attachments: list[MessageAttachment]
    reference: MessageReference | None


def id_of(text: str | None) -> int | None:
    """An id as discord.py holds it: an integer."""
    return None if text is None or text == "" else int(text)


def message_of(read: dict[str, Any]) -> DiscordMessage:
    """The message the native gateway wrote, as the package's object."""
    author, channel, guild, reference = (
        read["author"],
        read["channel"],
        read["guild"],
        read["reference"],
    )
    return DiscordMessage(
        id=id_of(read["id"]) or 0,
        content=read["content"],
        author=MessageAuthor(
            id=id_of(author["id"]),
            name=author["name"],
            display_name=author["display_name"],
            bot=author["bot"],
        ),
        channel=MessageChannel(id=id_of(channel["id"]) or 0, name=channel["name"]),
        guild=None if guild is None else MessageGuild(id=id_of(guild["id"]) or 0),
        attachments=[MessageAttachment(**attachment) for attachment in read["attachments"]],
        reference=None
        if reference is None
        else MessageReference(message_id=id_of(reference["message_id"])),
    )


def attributes_of(message: Any) -> dict[str, Any]:
    """What RoomKit's ``parse_discord_message`` reads of `message`, any
    object that carries discord.py's attributes, as the native reader takes
    it: each read as RoomKit reads it, its ids written in their digits."""
    author = getattr(message, "author", None)
    author_id = getattr(author, "id", None)
    channel = getattr(message, "channel", None)
    guild = getattr(message, "guild", None)
    reference = getattr(message, "reference", None)
    answered = getattr(reference, "message_id", None) if reference is not None else None
    attachments = list(getattr(message, "attachments", []) or [])
    return {
        "id": str(getattr(message, "id", "")),
        "content": getattr(message, "content", "") or "",
        "author": {
            "id": None if author_id is None else str(author_id),
            "name": getattr(author, "name", "") or "",
            "display_name": getattr(author, "display_name", None) or "",
            "bot": bool(getattr(author, "bot", False)),
        },
        "channel": {
            "id": str(getattr(channel, "id", "")),
            "name": getattr(channel, "name", "") or "",
        },
        "guild": None if guild is None else {"id": str(getattr(guild, "id", ""))},
        "attachments": [
            {
                "url": getattr(attachment, "url", "") or "",
                "content_type": getattr(attachment, "content_type", None),
                "filename": getattr(attachment, "filename", None),
                "size": getattr(attachment, "size", None),
            }
            for attachment in attachments
        ],
        "reference": None
        if reference is None
        else {"message_id": str(answered) if answered else None},
    }


def media_as_roomkit(message: Any) -> None:
    """Builds the media RoomKit's parser builds of `message`'s first
    attachment, as it builds it: what RoomKit's model refuses of it raises
    here, where the native reader leaves the message out."""
    attachments = list(getattr(message, "attachments", []) or [])
    if not attachments:
        return
    first = attachments[0]
    url = getattr(first, "url", "")
    if url:
        text = getattr(message, "content", "") or ""
        MediaContent(
            url=url,
            mime_type=getattr(first, "content_type", None) or "application/octet-stream",
            filename=getattr(first, "filename", None),
            size_bytes=getattr(first, "size", None),
            caption=text or None,
        )
