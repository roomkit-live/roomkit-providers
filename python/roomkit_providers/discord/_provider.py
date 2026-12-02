"""A RoomKit Discord source and provider over any Discord gateway the
native module holds, and the readers of a vendor's messages.

What RoomKit asks of its Discord source and of its provider is translated
here, once, for every Discord vendor the native module holds.

- The gateway is a RoomKit source (``BaseSourceProvider``). Started, it
  reads the native gateway's events as a stream, as RoomKit's source reads
  discord.py's: each in a task of its own, as discord.py dispatches each
  event; a message emitted, a reaction handed to ``on_event``, an exception
  of either logged and the reading going on. It is connected once the
  native gateway is; Discord closing it for good raises RoomKit's
  ``ProviderError``, its status ``ERROR``.
- The provider is a RoomKit ``DiscordProvider`` over the gateway's bot: the
  event crosses as JSON with the recipient; the result comes back as
  RoomKit's ``ProviderResult``, a refusal among them; an error raised in
  place of a result as RoomKit's ``ProviderError``, or Python's
  ``ValueError`` where RoomKit's raises one. How long the request took is
  written on the telemetry RoomKit's channel hands the provider
  (``roomkit.delivery.send_ms``), as RoomKit's own provider writes it.

A host's own parser is handed a ``DiscordMessage``: the attributes of
discord.py's message RoomKit's parser reads, and the bot's user id as
RoomKit hands it. A vendor's readers are module functions made here
(``message_reader``, ``parser_reader``).
"""

from __future__ import annotations

import asyncio
import inspect
import json
import logging
from collections.abc import Awaitable, Callable, Coroutine
from dataclasses import dataclass
from typing import Any, ClassVar

from pydantic import BaseModel
from roomkit.models.delivery import InboundMessage, ProviderResult
from roomkit.models.event import MediaContent, RoomEvent
from roomkit.providers.ai import ProviderError
from roomkit.providers.discord import DiscordProvider as RoomKitDiscordProvider
from roomkit.sources.base import BaseSourceProvider, EmitCallback, SourceStatus
from roomkit.telemetry.noop import NoopTelemetryProvider

from .. import _native, _process
from ..llm._failure import failing_as_roomkit
from ._config import Config, Veiled

logger = logging.getLogger("roomkit_providers.discord")

# A parser of a message: the message and the bot's own user id, as
# RoomKit's source hands them; None to leave the message out.
DiscordMessageParser = Callable[[Any, int | None], InboundMessage | None]
# What a reaction is handed to, sync or async: RoomKit's source's.
DiscordEventCallback = Callable[[dict[str, str]], Awaitable[None] | None]

# What a gateway that closed for good says, where Discord said nothing.
CLOSED = "Discord closed the gateway's connection"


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


def _id(text: str | None) -> int | None:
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
        id=_id(read["id"]) or 0,
        content=read["content"],
        author=MessageAuthor(
            id=_id(author["id"]),
            name=author["name"],
            display_name=author["display_name"],
            bot=author["bot"],
        ),
        channel=MessageChannel(id=_id(channel["id"]) or 0, name=channel["name"]),
        guild=None if guild is None else MessageGuild(id=_id(guild["id"]) or 0),
        attachments=[MessageAttachment(**attachment) for attachment in read["attachments"]],
        reference=None
        if reference is None
        else MessageReference(message_id=_id(reference["message_id"])),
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


class Gateway[C: BaseModel](BaseSourceProvider):
    """A RoomKit source over a Discord gateway the native module holds.

    A vendor's class is one statement, which names its configuration::

        class VendorGateway(Gateway[VendorConfig | RoomKitVendorConfig], config=VendorConfig):
            ...
    """

    _configured_by: ClassVar[type[Config]]
    """The gateway's configuration, which names its vendor."""

    def __init_subclass__(cls, *, config: type[Config] | None = None, **kwargs: Any) -> None:
        super().__init_subclass__(**kwargs)
        if config is None:
            if not hasattr(cls, "_configured_by"):
                raise TypeError("a Discord gateway's class names its configuration (config=...)")
            return
        cls._configured_by = config

    def __init__(
        self,
        config: C,
        channel_id: str = "discord",
        *,
        parser: DiscordMessageParser | None = None,
        on_event: DiscordEventCallback | None = None,
    ) -> None:
        """Build the gateway of ``config``, the provider's own configuration
        or RoomKit's of the same provider, whose messages arrive on the
        channel ``channel_id``: each read by ``parser`` where one is given,
        else as RoomKit's ``parse_discord_message`` reads it; each reaction
        handed to ``on_event``. The configuration is read once, here."""
        super().__init__()
        # From here on no frame holds the configuration as it shows itself.
        veiled = Veiled(config, type(self)._configured_by)
        if not veiled.taken():
            raise TypeError(
                "config must be the provider's own configuration, or RoomKit's of the same "
                "provider: one derived from either belongs to another provider"
            )
        _process.enter()
        with failing_as_roomkit():
            native = veiled.native_discord(channel_id, parser is not None)
        self._config = veiled.held()
        self._parser = parser
        self._on_event = on_event
        self._native = native
        self._handling: set[asyncio.Task[None]] = set()

    @property
    def name(self) -> str:
        """The source's name: ``discord:<channel_id>``."""
        return self._native.name

    async def start(self, emit: EmitCallback) -> None:
        """Connect to Discord's gateway as the bot, and emit each message it
        reads until the gateway is stopped. Discord closing the connection
        for good raises RoomKit's ``ProviderError``, the status ``ERROR``
        with its words."""
        self._reset_stop()
        self._set_status(SourceStatus.CONNECTING)
        _process.start()
        native = self._native
        watching: asyncio.Task[None] | None = None
        try:
            with failing_as_roomkit():
                events = await native.start()
                watching = asyncio.create_task(self._connected())
                try:
                    while (batch := await events.next()) is not None:
                        for item in json.loads(batch):
                            self._handle(item, emit)
                finally:
                    events.close()
            if native.status == "error":
                raise ProviderError(native.error or CLOSED, provider=native.label)
        except Exception as exc:
            self._set_status(SourceStatus.ERROR, str(exc))
            raise
        finally:
            if watching is not None:
                watching.cancel()
            await self._closed()

    async def stop(self) -> None:
        """Disconnect from Discord's gateway and stop receiving."""
        await super().stop()
        await self._closed()
        logger.info("Discord source stopped")

    async def _closed(self) -> None:
        """Close the native gateway's connection. It never raises: where
        nothing can be closed any more, in a forked child or once the
        interpreter is exiting, it does nothing."""
        if _process.forked():
            return
        try:
            await self._native.stop()
        except Exception:
            logger.debug("Error closing the Discord gateway", exc_info=True)

    async def _connected(self) -> None:
        """Marks the source connected once the native gateway is."""
        try:
            connected = await self._native.connected()
        except Exception:
            logger.debug("Waiting for the Discord gateway failed", exc_info=True)
            return
        if connected and not self._should_stop():
            self._set_status(SourceStatus.CONNECTED)
            logger.info("Discord gateway ready: %s", self.name)

    def _handle(self, item: dict[str, Any], emit: EmitCallback) -> None:
        """Hands `item`, an event of the native gateway, to a task of its
        own, as discord.py dispatches each event."""
        kind = item["kind"]
        work: Coroutine[Any, Any, None]
        if kind == "message":
            work = self._emitted(item["message"], emit)
        elif kind == "unparsed":
            work = self._parsed(item, emit)
        elif kind == "reaction" and self._on_event is not None:
            work = self._reacted(item["reaction"])
        else:
            return
        task = asyncio.create_task(work)
        self._handling.add(task)
        task.add_done_callback(self._handled)

    def _handled(self, task: asyncio.Task[None]) -> None:
        """An event handled: its exception logged, as discord.py logs one."""
        self._handling.discard(task)
        if task.cancelled():
            return
        error = task.exception()
        if error is not None:
            logger.error(
                "Ignoring exception in a Discord event",
                exc_info=(type(error), error, error.__traceback__),
            )

    async def _emitted(self, read: dict[str, Any], emit: EmitCallback) -> None:
        """Emits the message the native gateway read."""
        await emit(InboundMessage.model_validate(read))
        self._record_message()

    async def _parsed(self, item: dict[str, Any], emit: EmitCallback) -> None:
        """Emits what the host's parser reads of a message handed unparsed."""
        bot_user_id = item["bot_user_id"]
        parser = self._parser
        if parser is None:
            return
        parsed = parser(message_of(item["message"]), _id(bot_user_id))
        if parsed is not None:
            await emit(parsed)
            self._record_message()

    async def _reacted(self, reaction: dict[str, str]) -> None:
        """Hands a reaction to ``on_event``, awaited where it is async."""
        if self._on_event is None:
            return
        result = self._on_event(dict(reaction))
        if inspect.isawaitable(result):
            await result


class Provider[S](RoomKitDiscordProvider):
    """A RoomKit Discord provider over the bot of a Discord gateway the
    native module holds.

    Its name comes from the native bot, read once, when it is built. A
    vendor's class is one statement, which names its configuration::

        class VendorBot(Provider[VendorGateway], config=VendorConfig):
            ...
    """

    _configured_by: ClassVar[type[Config]]
    """The provider's configuration, which names its vendor."""

    def __init_subclass__(cls, *, config: type[Config] | None = None, **kwargs: Any) -> None:
        super().__init_subclass__(**kwargs)
        if config is None:
            if not hasattr(cls, "_configured_by"):
                raise TypeError("a Discord provider's class names its configuration (config=...)")
            return
        cls._configured_by = config

    def __init__(self, source: S) -> None:
        """Build the provider that sends beside ``source``, the gateway of
        the same provider: it sends while the gateway is connected."""
        if (
            not isinstance(source, Gateway)
            or type(source)._configured_by is not type(self)._configured_by
        ):
            raise TypeError("source must be the gateway of the same provider")
        _process.enter()
        with failing_as_roomkit():
            native = source._native.bot()
        self._source = source
        self._native = native
        self._name = native.name
        self._telemetry: Any = None

    @property
    def name(self) -> str:
        """The name RoomKit records the provider under: ``discord``."""
        return self._name

    async def send(self, event: RoomEvent, to: str) -> ProviderResult:
        """Send ``event`` to the Discord channel ``to``: what the vendor
        makes of that is its own, as RoomKit's provider makes it."""
        _process.start()
        given = await self._called(self._native.send(event.model_dump_json(), str(to)))
        return ProviderResult.model_validate_json(given)

    async def send_reaction(self, channel_id: str, message_id: str, emoji: str) -> None:
        """Add the reaction ``emoji`` to the message ``message_id`` of the
        channel ``channel_id``, as RoomKit's provider adds one."""
        _process.start()
        await self._called(self._native.send_reaction(str(channel_id), str(message_id), emoji))

    async def _called(
        self, call: Awaitable[tuple[str | BaseException, list[tuple[float, str]]]]
    ) -> str:
        """What `call` gave, as JSON, once the measures it took are
        written; what it raised in its place, raised."""
        with failing_as_roomkit():
            given, send_ms = await call
            # A provider may measure its request and fail after it: the
            # measure is written first, as RoomKit's own providers write it.
            for measured, provider in send_ms:
                self._measured(measured, provider)
            if isinstance(given, BaseException):
                raise given
        return given

    def _measured(self, send_ms: float, provider: str) -> None:
        """Writes how long the provider's request took on the telemetry
        RoomKit's channel handed the provider, under the provider the
        measure names."""
        telemetry = self._telemetry or NoopTelemetryProvider()
        telemetry.record_metric(
            "roomkit.delivery.send_ms",
            send_ms,
            unit="ms",
            attributes={"provider": provider},
        )

    async def close(self) -> None:
        """Release what the provider holds: the gateway's connection stays
        the gateway's. It never raises: where nothing can be released any
        more, in a forked child or once the interpreter is exiting, it does
        nothing."""
        if _process.forked():
            return
        _process.start()
        try:
            await self._native.close()
        except RuntimeError:
            return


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


def message_reader(vendor: str) -> Callable[..., InboundMessage | None]:
    """The vendor's ``parse_discord_message(message, channel_id, *,
    bot_user_id=None, ignore_bots=True)``."""

    def parse_discord_message(
        message: Any,
        channel_id: str,
        *,
        bot_user_id: int | None = None,
        ignore_bots: bool = True,
    ) -> InboundMessage | None:
        """Read a Discord message into an ``InboundMessage``: RoomKit's
        function of the same name. ``message`` is any object that carries
        discord.py's attributes, the package's ``DiscordMessage`` among
        them. None for the bot's own message, another bot's where
        ``ignore_bots``, and one that carries neither text nor an
        attachment. An attachment RoomKit's ``MediaContent`` refuses raises
        its ``ValidationError``, as RoomKit's function does."""
        author = getattr(message, "author", None)
        if bot_user_id is not None and getattr(author, "id", None) == bot_user_id:
            return None
        if ignore_bots and getattr(author, "bot", False):
            return None
        media_as_roomkit(message)
        _process.start()
        attributes = json.dumps(attributes_of(message))
        with failing_as_roomkit():
            read = _native.discord_read(vendor, attributes, channel_id, None, ignore_bots)
        parsed = json.loads(read)
        return None if parsed is None else InboundMessage.model_validate(parsed)

    return parse_discord_message


def parser_reader(vendor: str) -> Callable[..., DiscordMessageParser]:
    """The vendor's ``default_message_parser(channel_id, *,
    ignore_bots=True)``."""
    read = message_reader(vendor)

    def default_message_parser(
        channel_id: str, *, ignore_bots: bool = True
    ) -> DiscordMessageParser:
        """A parser bound to ``channel_id`` and the ``ignore_bots`` policy:
        RoomKit's function of the same name."""

        def parser(message: Any, bot_user_id: int | None) -> InboundMessage | None:
            return read(message, channel_id, bot_user_id=bot_user_id, ignore_bots=ignore_bots)

        return parser

    return default_message_parser
