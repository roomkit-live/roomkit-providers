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


def _same_id(held: Any, other: object) -> bool:
    """discord.py's equality of its objects that have an id: of the same
    class, and of the same id."""
    return isinstance(other, type(held)) and other.id == held.id


def _id_hash(held: Any) -> int:
    """discord.py's hash of its objects that have an id: the id's bits past
    its timestamp's."""
    return (held.id or 0) >> 22


@dataclass(frozen=True, eq=False)
class MessageAuthor:
    """Who wrote a message: discord.py's ``message.author``. Equal to
    another of the same id, and hashed by it, as discord.py's user."""

    id: int | None
    name: str
    # The member's nickname in a guild, else the user's global name, else
    # the user's name.
    display_name: str
    bot: bool

    __eq__ = _same_id
    __hash__ = _id_hash


@dataclass(frozen=True, eq=False)
class MessageChannel:
    """The channel a message was posted in: discord.py's
    ``message.channel``. A direct message's has the name ``""``, where
    discord.py's ``DMChannel`` has no ``name``. Equal to another of the same
    id, and hashed by it, as discord.py's channel."""

    id: int
    name: str

    __eq__ = _same_id
    __hash__ = _id_hash


@dataclass(frozen=True, eq=False)
class MessageGuild:
    """The guild a message was posted in: discord.py's ``message.guild``.
    Equal to another of the same id, and hashed by it, as discord.py's
    guild."""

    id: int

    __eq__ = _same_id
    __hash__ = _id_hash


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


@dataclass(frozen=True, eq=False)
class DiscordMessage:
    """A Discord message as RoomKit's ``parse_discord_message`` reads it:
    the attributes of discord.py's ``Message`` it reads, each as discord.py
    holds it, its ids integers. What a gateway's ``parser`` is handed.
    Equal to another of the same id, and hashed by it, as discord.py's
    message."""

    id: int
    content: str
    author: MessageAuthor
    channel: MessageChannel
    # None in a direct message.
    guild: MessageGuild | None
    attachments: list[MessageAttachment]
    reference: MessageReference | None

    __eq__ = _same_id
    __hash__ = _id_hash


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


def _text(value: Any) -> str:
    """A name or a URL as the native reader takes it: its text. Where
    RoomKit keeps what is no text as it is, the native reader holds its
    text; None, ``""``."""
    return "" if value is None else str(value)


def _other_attachment(attachment: Any) -> dict[str, Any]:
    """An attachment past the first, as the native reader takes it: RoomKit
    reads its URL alone."""
    url = _text(getattr(attachment, "url", ""))
    return {"url": url, "content_type": None, "filename": None, "size": None}


def attributes_of(message: Any, media: MediaContent | None) -> dict[str, Any]:
    """What RoomKit's ``parse_discord_message`` reads of `message`, any
    object that carries discord.py's attributes, as the native reader takes
    it: each read as RoomKit reads it, its ids written in their digits; its
    first attachment as `media`, RoomKit's model of it, where it has a
    URL."""
    author = getattr(message, "author", None)
    author_id = getattr(author, "id", None)
    channel = getattr(message, "channel", None)
    guild = getattr(message, "guild", None)
    reference = getattr(message, "reference", None)
    answered = getattr(reference, "message_id", None) if reference is not None else None
    attachments = [_other_attachment(other) for other in getattr(message, "attachments", []) or []]
    if media is not None:
        attachments[0] = {
            "url": media.url,
            "content_type": media.mime_type,
            "filename": media.filename,
            "size": media.size_bytes,
        }
    return {
        "id": str(getattr(message, "id", "")),
        "content": getattr(message, "content", "") or "",
        "author": {
            "id": None if author_id is None else str(author_id),
            "name": _text(getattr(author, "name", "")),
            "display_name": _text(getattr(author, "display_name", None) or ""),
            "bot": bool(getattr(author, "bot", False)),
        },
        "channel": {
            "id": str(getattr(channel, "id", "")),
            "name": _text(getattr(channel, "name", "") or ""),
        },
        "guild": None if guild is None else {"id": str(getattr(guild, "id", ""))},
        "attachments": attachments,
        "reference": None
        if reference is None
        else {"message_id": str(answered) if answered else None},
    }


def media_as_roomkit(message: Any) -> MediaContent | None:
    """The media RoomKit's parser builds of `message`'s first attachment,
    built as it builds it, None where it has no URL: what RoomKit's model
    refuses of it raises here, where the native reader leaves the message
    out."""
    attachments = list(getattr(message, "attachments", []) or [])
    if not attachments:
        return None
    first = attachments[0]
    url = getattr(first, "url", "")
    if not url:
        return None
    text = getattr(message, "content", "") or ""
    return MediaContent(
        url=url,
        mime_type=getattr(first, "content_type", None) or "application/octet-stream",
        filename=getattr(first, "filename", None),
        size_bytes=getattr(first, "size", None),
        caption=text or None,
    )
