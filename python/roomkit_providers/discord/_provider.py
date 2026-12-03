"""A RoomKit Discord source and provider over any Discord gateway the
native module holds, and the readers of a vendor's messages.

What RoomKit asks of its Discord source and of its provider is translated
here, once, for every Discord vendor the native module holds.

- The gateway is a RoomKit source (``BaseSourceProvider``). Started, it
  reads the native gateway's events as a stream, as RoomKit's source reads
  discord.py's: each in a task of its own, as discord.py dispatches each
  event; a message emitted, a reaction handed to ``on_event`` (the bot's
  own dropped), an exception of either logged and the reading going on. A
  message whose first attachment RoomKit's ``MediaContent`` refuses, which
  RoomKit's default parser raises of, is logged as an error, and left
  out. It is connected once the native gateway is; Discord closing it for
  good raises RoomKit's ``ProviderError``, its status ``ERROR``.
- The provider is a RoomKit ``DiscordProvider`` over the gateway's bot: the
  event crosses as JSON with the recipient; the result comes back as
  RoomKit's ``ProviderResult``, a refusal among them; an error raised in
  place of a result as RoomKit's ``ProviderError``, or Python's
  ``ValueError`` where RoomKit's raises one. How long the request took is
  written on the telemetry RoomKit's channel hands the provider
  (``roomkit.delivery.send_ms``), as RoomKit's own provider writes it; a
  send Discord refused, or that got no answer, is logged as the warning
  RoomKit's provider logs.

A host's own parser is handed a ``DiscordMessage`` (``_message``). A
vendor's readers are module functions made here (``message_reader``,
``parser_reader``).
"""

from __future__ import annotations

import asyncio
import inspect
import json
import logging
from collections.abc import Awaitable, Callable, Coroutine
from contextlib import suppress
from functools import partial
from typing import Any, ClassVar

from pydantic import BaseModel, ValidationError
from roomkit.models.delivery import InboundMessage, ProviderResult
from roomkit.models.event import RoomEvent
from roomkit.providers.ai import ProviderError
from roomkit.providers.discord import DiscordProvider as RoomKitDiscordProvider
from roomkit.sources.base import BaseSourceProvider, EmitCallback, SourceStatus
from roomkit.telemetry.noop import NoopTelemetryProvider

from .. import _native, _process
from .._unheld import held, unheld
from ..llm._failure import failing_as_roomkit
from ._config import Config, Veiled
from ._message import DiscordMessageParser, attributes_of, id_of, media_as_roomkit, message_of

# RoomKit's loggers: a host that listens to RoomKit's source and provider
# hears these as it hears RoomKit's. discord.py's client logs what a handler
# of RoomKit's source raises: this package's handlers, on its logger.
logger = logging.getLogger("roomkit.sources.discord")
provider_logger = logging.getLogger("roomkit.providers.discord")
client_logger = logging.getLogger("discord.client")

# What a reaction is handed to, sync or async: RoomKit's source's.
DiscordEventCallback = Callable[[dict[str, str]], Awaitable[None] | None]

# What the native bot's send or reaction gives: the result as JSON or the
# exception raised in its place, each measure of a request with the
# provider it names, and the warning RoomKit's provider logs of it.
Sent = tuple[str | BaseException, list[tuple[float, str]], str | None]

# What a gateway that closed for good says, where Discord said nothing.
CLOSED = "Discord closed the gateway's connection"
# Why a start is refused while another runs, as the native gateway says it.
STARTED = "the gateway is started already"
# What the native bot and RoomKit's provider say of an id that is no
# Discord id, before the id.
NOT_AN_ID = "not a Discord id: "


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
        # Each start running, held while it runs (``held``).
        self._starts: set[asyncio.Task[Any]] = set()
        # The start that owns the native gateway's connection: the one whose
        # native start succeeded, until a stop closed it or the start ended.
        # Starts and stops take turns on the native gateway, by a lock of the
        # event loop that runs them.
        self._running: object | None = None
        self._turns: tuple[asyncio.AbstractEventLoop, asyncio.Lock] | None = None

    @property
    def name(self) -> str:
        """The source's name: ``discord:<channel_id>``."""
        return self._native.name

    async def start(self, emit: EmitCallback) -> None:
        """Connect to Discord's gateway as the bot, and emit each message it
        reads until the gateway is stopped. Discord closing the connection
        for good raises RoomKit's ``ProviderError``, the status ``ERROR``
        with its words. A start while another runs is refused with
        RoomKit's ``ProviderError``, the running one left as it is."""
        _process.start()
        with held(self._starts):
            await self._reading(emit)

    async def _reading(self, emit: EmitCallback) -> None:
        """The start's work: the native gateway started, its events read
        until they end, and its connection released."""
        native = self._native
        loop = asyncio.get_running_loop()
        mine = object()
        events = await self._started(mine)
        watching = asyncio.create_task(self._connected())
        try:
            with failing_as_roomkit():
                try:
                    while (batch := await unheld(events.next())) is not None:
                        for item in json.loads(batch):
                            self._handle(item, emit)
                finally:
                    events.close()
            if self._running is mine and native.status == "error":
                raise ProviderError(native.error or CLOSED, provider=native.label)
        except Exception as exc:
            if self._running is mine:
                self._set_status(SourceStatus.ERROR, str(exc))
            raise
        finally:
            # A start abandoned with its event loop, the loop closed, is
            # collected with its source once nothing else holds them: the
            # collector closes it, outside any loop, where it cancels and
            # waits on nothing, and the source's end closes the connection.
            # Its loop no longer running but open, it leaves the connection
            # to a stop.
            if _running_loop() is loop:
                watching.cancel()
                await self._released(mine)

    async def _started(self, mine: object) -> _native._Stream:
        """The native gateway started, for the start `mine`: its stream of
        events. Refused while another start owns the gateway, before
        anything of the source changes."""
        native = self._native
        async with self._turn():
            if self._running is not None:
                raise ProviderError(
                    f"{native.label}: {STARTED}", provider=native.label, before_request=True
                )
            self._reset_stop()
            self._set_status(SourceStatus.CONNECTING)
            try:
                with failing_as_roomkit():
                    events = await native.start()
            except asyncio.CancelledError:
                await self._closed_quietly()
                raise
            except Exception as exc:
                self._set_status(SourceStatus.ERROR, str(exc))
                raise
            self._running = mine
            return events

    async def _released(self, mine: object) -> None:
        """Closes the native gateway's connection where the start `mine`
        still owns it: never one a stop ended and a newer start opened."""
        async with self._turn():
            if self._running is not mine:
                return
            self._running = None
            await self._closed_quietly()

    async def stop(self) -> None:
        """Disconnect from Discord's gateway and stop receiving. A stop cut
        before the connection is closed leaves it to the start that owns
        it, which closes it as it ends. A close that fails is logged, as
        RoomKit's stop logs it."""
        async with self._turn():
            await super().stop()
            try:
                await self._closed()
            except Exception:
                logger.debug("Error closing Discord client", exc_info=True)
            self._running = None
        logger.info("Discord source stopped")

    def _turn(self) -> asyncio.Lock:
        """The lock starts and stops take turns by, of the running event
        loop: a gateway driven by one loop after another takes a new one."""
        loop = asyncio.get_running_loop()
        if self._turns is None or self._turns[0] is not loop:
            self._turns = (loop, asyncio.Lock())
        return self._turns[1]

    async def _closed(self) -> None:
        """Close the native gateway's connection; what the close raises,
        once the interpreter is exiting among others, is the caller's. In a
        forked child, where nothing can be closed any more, it does
        nothing."""
        if _process.forked():
            return
        await self._native.stop()

    async def _closed_quietly(self) -> None:
        """Close the native gateway's connection as a start ends, as
        RoomKit's start closes its client: what the close raises is
        suppressed."""
        with suppress(Exception):
            await self._closed()

    async def _connected(self) -> None:
        """Marks the source connected once the native gateway is."""
        try:
            connected = await unheld(self._native.connected())
        except Exception:
            logger.debug("Waiting for the Discord gateway failed", exc_info=True)
            return
        if connected and not self._should_stop():
            self._set_status(SourceStatus.CONNECTED)

    def _handle(self, item: dict[str, Any], emit: EmitCallback) -> None:
        """Hands `item`, an event of the native gateway, to a task of its
        own, as discord.py dispatches each event to the handler of RoomKit's
        source it names; logs a line as RoomKit's source logs it."""
        kind = item["kind"]
        work: Coroutine[Any, Any, None]
        if kind == "message":
            handler, work = "on_message", self._emitted(item["message"], emit)
        elif kind == "unparsed":
            handler, work = "on_message", self._parsed(item, emit)
        elif kind == "reaction" and self._on_event is not None:
            reaction = item["reaction"]
            handler, work = f"on_raw_reaction_{reaction['action']}", self._reacted(reaction)
        elif kind == "refused":
            # RoomKit's default parser raises of the message, in its handler.
            _ignored("on_message", _refusal(item))
            return
        elif kind == "logged":
            _logged(item["line"])
            return
        else:
            return
        task = asyncio.create_task(work)
        self._handling.add(task)
        task.add_done_callback(partial(self._handled, handler))

    def _handled(self, handler: str, task: asyncio.Task[None]) -> None:
        """An event handled by the handler of RoomKit's source named
        `handler`: what it raised logged, as discord.py logs it."""
        self._handling.discard(task)
        if task.cancelled():
            return
        error = task.exception()
        if error is not None:
            _ignored(handler, error)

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
        parsed = parser(message_of(item["message"]), id_of(bot_user_id))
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
        given = await self._called(lambda: self._native.send(event.model_dump_json(), str(to)))
        return ProviderResult.model_validate_json(given)

    async def send_reaction(self, channel_id: str, message_id: str, emoji: str) -> None:
        """Add the reaction ``emoji`` to the message ``message_id`` of the
        channel ``channel_id``, as RoomKit's provider adds one: none in a
        channel the bot cannot find or that takes no message (a category,
        a forum, a media channel). An id that is no Discord id raises
        ``ValueError`` in RoomKit's words, which name the value as the
        caller gave it."""
        _process.start()
        given = (channel_id, message_id)
        channel, message = (_handed(value) for value in given)
        try:
            await self._called(lambda: self._native.send_reaction(channel, message, emoji))
        except ValueError as refused:
            reworded = _as_given(refused, given)
            if reworded is None:
                raise
            raise reworded from None

    async def _called(self, call: Callable[[], Awaitable[Sent]]) -> str:
        """What `call`, the native bot's call, gave, as JSON, once the
        measures it took are written and the warning RoomKit's provider
        logs of it logged; what it raised in its place, raised. The call is
        made here: what the native bot refuses before it sends is RoomKit's
        error too."""
        with failing_as_roomkit():
            given, send_ms, warning = await call()
            # A provider may measure its request and fail after it: the
            # measure is written first, as RoomKit's own providers write it.
            for measured, provider in send_ms:
                self._measured(measured, provider)
            if warning is not None:
                provider_logger.warning("%s", warning)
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


def _handed(value: object) -> str:
    """The text the native bot is handed of an id, `value`: ``str()`` of it,
    each lone surrogate, which no text crosses with, written ``?``. Neither
    is in a Discord id: the bot refuses the text where RoomKit refuses the
    value."""
    return str(value).encode("utf-8", "replace").decode("utf-8")


def _as_given(refused: ValueError, given: tuple[object, ...]) -> ValueError | None:
    """`refused`, the native bot's refusal of an id that is no Discord id,
    in RoomKit's words of the caller's value among `given`, in the order
    the bot reads them: the bot names the text it was handed (`_handed`),
    where RoomKit names the value itself (``-5``, not ``'-5'``). None for
    any other refusal."""
    for value in given:
        if str(refused) == f"{NOT_AN_ID}{_handed(value)!r}":
            return ValueError(f"{NOT_AN_ID}{value!r}")
    return None


def _ignored(handler: str, error: BaseException) -> None:
    """Logs `error`, raised by the handler of RoomKit's source named
    `handler`, as discord.py's client logs one: ``on_error``'s line."""
    client_logger.error(
        "Ignoring exception in %s", handler, exc_info=(type(error), error, error.__traceback__)
    )


def _refusal(item: dict[str, Any]) -> Exception:
    """What RoomKit's default parser raises of the message of `item`, whose
    first attachment the native reader refused: RoomKit's model's
    ``ValidationError``, the media built as that parser builds it. The
    native reader's reason, where RoomKit's model takes the attachment."""
    try:
        media_as_roomkit(message_of(item["message"]))
    except ValidationError as refused:
        return refused
    return ValueError(item["reason"])


def _logged(line: dict[str, Any]) -> None:
    """Logs `line`, a line the native gateway handed on, as RoomKit's source
    logs it: ready, its ``on_ready``'s line."""
    if line["name"] != "ready":
        return
    guilds = line["guilds"]
    logger.info(
        "Discord gateway ready as %s in %d server(s): %s",
        line["user"],
        len(guilds),
        ", ".join(guilds) or "<none>",
    )


def _running_loop() -> asyncio.AbstractEventLoop | None:
    """The event loop running in this thread, if one is."""
    try:
        return asyncio.get_running_loop()
    except RuntimeError:
        return None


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
        media = media_as_roomkit(message)
        _process.start()
        attributes = json.dumps(attributes_of(message, media))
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
