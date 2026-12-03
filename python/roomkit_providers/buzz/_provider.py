"""A RoomKit Buzz source and provider over any Buzz relay source the native
module holds, and the readers of a vendor's events.

What RoomKit asks of its Buzz source and of its provider is translated
here, once, for every Buzz vendor the native module holds.

- The source is a RoomKit source (``BaseSourceProvider``). Started, it
  reads the native source's events as a stream, one at a time, as
  RoomKit's source reads its relay's: the native source reads the relay's
  next event once this one is handled. A message is emitted; an event
  handed unparsed is read by the host's ``parser``, then emitted; a
  reaction is handed to ``on_event`` and an owner's command to
  ``on_owner_command``, an exception of either logged. Each line RoomKit's
  source logs is logged in its words, at its level, on its logger
  (``roomkit.sources.buzz``), in its order among the events: the native
  source hands on what it names. An exception of the parser or of the emit
  ends the connection, as RoomKit's does: the source stands in error, in
  RoomKit's words of a failure, and connects again. Each status the native
  source sets is the source's, in its order among the events, told to the
  kit as RoomKit's are. A relay that closed for good (the community deleted)
  ends the start, the listener ``_watch_end`` names told; an owner's
  ``!shutdown``, where no ``on_owner_command`` takes it, stops the source.
- The provider is a RoomKit ``BuzzRelayProvider`` over the source's agent:
  the event crosses as JSON with the recipient; the result comes back as
  RoomKit's ``ProviderResult``, a request that failed among them, logged
  as the warning RoomKit's provider logs, on its logger
  (``roomkit.providers.buzz``); an error raised in place of a
  result as RoomKit's ``ProviderError``.

A vendor's readers are module functions made here (``event_reader``,
``parser_reader``, ``reaction_reader``).
"""

from __future__ import annotations

import asyncio
import inspect
import json
import logging
import weakref
from collections.abc import Awaitable, Callable
from typing import Any, ClassVar

from pydantic import BaseModel
from roomkit.models.delivery import InboundMessage, ProviderResult
from roomkit.models.event import RoomEvent
from roomkit.providers.ai import ProviderError
from roomkit.providers.buzz import BuzzRelayProvider as RoomKitBuzzRelayProvider
from roomkit.sources.base import BaseSourceProvider, EmitCallback, SourceStatus

from .. import _native, _process
from ..llm._failure import failing_as_roomkit
from ._config import Config, Veiled
from ._failure import failure_text

# RoomKit's loggers: a host that listens to RoomKit's source and provider
# hears these as it hears RoomKit's.
logger = logging.getLogger("roomkit.sources.buzz")
provider_logger = logging.getLogger("roomkit.providers.buzz")

# What reads an event into a message, handed the event and the agent's own
# public key in hex: RoomKit's ``BuzzMessageParser``.
BuzzMessageParser = Callable[[dict[str, Any], str | None], InboundMessage | None]
# What a reaction is handed to, sync or async: RoomKit's source's.
BuzzEventCallback = Callable[[dict[str, Any]], Awaitable[None] | None]
# What an owner's command is handed to, with its event, sync or async:
# RoomKit's source's.
BuzzOwnerCommandCallback = Callable[[str, dict[str, Any]], Awaitable[None] | None]

# What the native provider's send gives: the result as JSON or the
# exception raised in its place, and the warning RoomKit's provider logs of
# it.
Sent = tuple[str | BaseException, str | None]

# Why a start is refused while another runs, as the native source says it.
STARTED = "the source is started already"
# The error of a source whose relay closed for good, as the native source
# says it: RoomKit's words.
DELETED = "community deleted (close 1008)"

# Each line the native source hands on, as RoomKit's source logs it: its
# level, its words, and what fills them, in order: a member of the line, or
# the source's ``channel`` or ``relay_channel``.
LINES: dict[str, tuple[int, str, tuple[str, ...]]] = {
    "owner_commands_armed": (
        logging.INFO,
        "Buzz owner commands armed on %s (owner %s…)",
        ("channel", "owner"),
    ),
    "owner_command": (
        logging.INFO,
        "Buzz owner command !%s on %s (owner %s…)",
        ("command", "channel", "owner"),
    ),
    "stale_owner_command": (
        logging.INFO,
        "Ignoring stale owner command !%s on %s (issued before this start)",
        ("command", "channel"),
    ),
    "relay_restarting": (
        logging.INFO,
        "Buzz source %s: relay restarting (close code 1012), reconnecting",
        ("channel",),
    ),
    "auto_join_failed": (
        logging.WARNING,
        "Buzz auto-join failed for %s: %s",
        ("relay_channel", "error"),
    ),
    "auto_join_not_accepted": (
        logging.INFO,
        "Buzz auto-join not accepted for %s: %s",
        ("relay_channel", "message"),
    ),
    "event_not_verified": (
        logging.WARNING,
        "Buzz source %s: event %s does not verify, dropped",
        ("channel", "id"),
    ),
    "presence_failed": (
        logging.WARNING,
        "Buzz presence publish failed (retrying next beat): %s",
        ("error",),
    ),
}


class Source[C: BaseModel](BaseSourceProvider):
    """A RoomKit source over a Buzz relay source the native module holds.

    A vendor's class is one statement, which names its configuration::

        class VendorSource(Source[VendorConfig | RoomKitVendorConfig], config=VendorConfig):
            ...
    """

    _configured_by: ClassVar[type[Config]]
    """The source's configuration, which names its vendor."""

    def __init_subclass__(cls, *, config: type[Config] | None = None, **kwargs: Any) -> None:
        super().__init_subclass__(**kwargs)
        if config is None:
            if not hasattr(cls, "_configured_by"):
                raise TypeError("a Buzz source's class names its configuration (config=...)")
            return
        cls._configured_by = config

    def __init__(
        self,
        config: C,
        channel_id: str = "buzz",
        *,
        relay_channel_id: str,
        parser: BuzzMessageParser | None = None,
        kinds: list[int] | None = None,
        on_event: BuzzEventCallback | None = None,
        on_owner_command: BuzzOwnerCommandCallback | None = None,
    ) -> None:
        """Build the source of ``config``, the provider's own configuration
        or RoomKit's of the same provider, which reads the relay channel
        ``relay_channel_id`` (its UUID) into the channel ``channel_id``.

        ``kinds`` are the Nostr kinds it subscribes to: chat messages
        (kind 9) unless named, and reactions and deletions too (kinds 7 and
        5) where ``on_event`` is given. Each event is read by ``parser``
        where one is given, else as RoomKit's ``parse_buzz_event`` reads
        it. ``on_event`` is handed each reaction added or retracted,
        ``on_owner_command`` each command of the agent's owner, where the
        configuration obeys them. The configuration is read once, here."""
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
            native = veiled.native_buzz(
                channel_id, relay_channel_id, kinds, on_event is not None, parser is not None
            )
        self._config = veiled.held()
        self._channel_id = channel_id
        self._relay_channel_id = relay_channel_id
        self._parser = parser
        self._on_event = on_event
        self._on_owner_command: BuzzOwnerCommandCallback | None = None
        self._native = native
        self._end_listener: Callable[[], None] | None = None
        # The start that owns the native source's connection: the one that
        # asked the native source to start, from that moment, until a stop
        # closed it, the native start failed or the start ended. Starts and
        # stops take turns on the native source, by a lock of the event loop
        # that runs them.
        self._running: object | None = None
        self._turns: tuple[asyncio.AbstractEventLoop, asyncio.Lock] | None = None
        self.on_owner_command = on_owner_command

    @property
    def channel_id(self) -> str:
        """The RoomKit channel the source feeds: ``attach_source``'s key."""
        return self._channel_id

    @property
    def name(self) -> str:
        """The source's name: ``buzz:<channel_id>``."""
        return self._native.name

    @property
    def on_owner_command(self) -> BuzzOwnerCommandCallback | None:
        """What the owner's commands are handed to: settable, so that a
        runner takes them over, RoomKit's ``BuzzAgent`` among them. While
        none is set, ``!shutdown`` stops the source."""
        return self._on_owner_command

    @on_owner_command.setter
    def on_owner_command(self, callback: BuzzOwnerCommandCallback | None) -> None:
        self._on_owner_command = callback
        self._native.set_owner_commands(callback is not None)

    def _watch_end(self, listener: Callable[[], None] | None) -> None:
        """Tell ``listener`` when ``start()`` ends without ``stop()`` having
        asked it to, in place of the one before; None tells no one.
        RoomKit's ``BuzzAgent`` listens: a kit takes such an end for a
        clean stop, and restarts nothing."""
        self._end_listener = listener

    def _set_status(self, status: SourceStatus, error: str | None = None) -> None:
        """Set the status, unless a stop was asked: the stop's ``STOPPED``
        is the last status a stopped source says, as RoomKit's."""
        if self._should_stop() and status != SourceStatus.STOPPED:
            return
        super()._set_status(status, error)

    async def start(self, emit: EmitCallback) -> None:
        """Connect to the relay as the agent, and emit each message it reads
        until the source is stopped, connecting again whenever the
        connection is lost. It returns once stopped, or once the relay
        closed for good. A start while another runs is refused with
        RoomKit's ``ProviderError``, the running one left as it is."""
        _process.start()
        loop = asyncio.get_running_loop()
        mine = object()
        events, turns = await self._started(mine)
        try:
            with failing_as_roomkit():
                try:
                    while (batch := await _taken(events)) is not None:
                        for item in json.loads(batch):
                            await self._handle(item, emit, turns)
                finally:
                    events.close()
            # A start a stop ended says it stopped, unless a newer start
            # owns the source, or is starting it.
            if self._running in (mine, None):
                await self._ended()
        finally:
            # A start abandoned with its event loop, the loop closed, is
            # collected with its source once nothing else holds them: the
            # collector closes it, outside any loop, where it waits on
            # nothing, and the source's end closes the connection. Its loop
            # no longer running but open, it leaves the connection to a stop.
            if _running_loop() is loop:
                await self._released(mine)

    async def _started(self, mine: object) -> tuple[_native._Stream, _native._BuzzTurns]:
        """The native source started, for the start `mine`: its stream of
        events and the turns it is read by. Refused while another start
        owns the source, before anything of the source changes."""
        native = self._native
        async with self._turn():
            if self._running is not None:
                raise ProviderError(
                    f"{native.label}: {STARTED}", provider=native.label, before_request=True
                )
            self._reset_stop()
            self._set_status(SourceStatus.CONNECTING)
            # Owned from here: a start a stop ended before, whose events end
            # while this one waits for the native start, leaves it alone.
            self._running = mine
            try:
                with failing_as_roomkit():
                    return await native.start()
            except asyncio.CancelledError:
                # A start cancelled while it connects closes, as RoomKit's
                # closes its client: no goodbye.
                self._running = None
                await self._closed()
                raise
            except Exception as exc:
                self._running = None
                self._set_status(SourceStatus.ERROR, str(exc))
                raise

    async def _ended(self) -> None:
        """What the start says once the native source's events ended: a
        relay that closed for good tells the listener ``_watch_end`` names;
        a source the owner's ``!shutdown`` stopped is stopped, as RoomKit's
        stops itself. A stopped source's error is cleared, as RoomKit's
        start clears it as it returns."""
        if not self._should_stop():
            if self._native.status == SourceStatus.ERROR:
                listener = self._end_listener
                if listener is not None:
                    listener()
                return
            await super().stop()
            logger.info("Buzz source %s stopped", self._channel_id)
        self._set_status(SourceStatus.STOPPED)

    async def _released(self, mine: object) -> None:
        """Closes the native source's connection where the start `mine`
        still owns it, without its goodbye, as RoomKit's start closes its
        client as it ends, a cancelled one too: never one a stop ended and a
        newer start opened."""
        async with self._turn():
            if self._running is not mine:
                return
            self._running = None
            await self._closed()

    async def stop(self) -> None:
        """Stop receiving and close the relay connection, the agent's
        goodbye said: offline where it announces its presence, out of the
        channel where it leaves on stop. A stop cut once it asked the native
        source to stop skips the rest of the goodbye, and closes the
        connection before the cancellation goes on, as RoomKit's stop closes
        its client however it ends. A stop cut while it waits for its turn
        leaves the connection to the start that owns it, which closes it as
        it ends."""
        async with self._turn():
            await super().stop()
            try:
                await self._ended_by(self._native.stop)
            except asyncio.CancelledError:
                await self._ended_by(self._native.close_now)
                raise
            self._running = None
        logger.info("Buzz source %s stopped", self._channel_id)

    def _turn(self) -> asyncio.Lock:
        """The lock starts and stops take turns by, of the running event
        loop: a source driven by one loop after another takes a new one."""
        loop = asyncio.get_running_loop()
        if self._turns is None or self._turns[0] is not loop:
            self._turns = (loop, asyncio.Lock())
        return self._turns[1]

    async def _closed(self) -> None:
        """Close the native source's connection without its goodbye."""
        await self._ended_by(self._native.close)

    async def _ended_by(self, end: Callable[[], Awaitable[None]]) -> None:
        """End the native source by `end`, its stop or its close. It never
        raises: where nothing can be closed any more, in a forked child or
        once the interpreter is exiting, it does nothing."""
        if _process.forked():
            return
        try:
            await end()
        except Exception:
            logger.debug("Error closing the Buzz source", exc_info=True)

    async def _handle(
        self, item: dict[str, Any], emit: EmitCallback, turns: _native._BuzzTurns
    ) -> None:
        """Handles `item`, an event of the native source, then lets the
        source read the next; a status is the source's at once. What fails
        the handling fails the connection, in RoomKit's words of a
        failure."""
        if item["kind"] == "status":
            self._statused(item["status"], item["error"])
            return
        if item["kind"] == "logged":
            self._logged(item["line"])
            return
        failure: str | None = None
        try:
            await self._handled(item, emit)
        except Exception as exc:
            failure = failure_text(exc)
        finally:
            turns.handled(failure)

    def _statused(self, status: str, error: str | None) -> None:
        """Sets the status the native source set, and logs its error as
        RoomKit's source logs it."""
        self._set_status(SourceStatus(status), error)
        if status != SourceStatus.ERROR or self._should_stop():
            return
        if error == DELETED:
            logger.error(
                "Buzz source %s: the relay closed with 1008, the community is deleted; "
                "not reconnecting",
                self._channel_id,
            )
            return
        logger.warning("Buzz source %s error: %s", self._channel_id, error)

    def _logged(self, line: dict[str, Any]) -> None:
        """Logs `line`, a line the native source handed on, as RoomKit's
        source logs it."""
        level, words, names = LINES[line["name"]]
        known = {"channel": self._channel_id, "relay_channel": self._relay_channel_id, **line}
        logger.log(level, words, *(known[name] for name in names))

    async def _handled(self, item: dict[str, Any], emit: EmitCallback) -> None:
        """Handles `item`, an event the native source handed on: emitted,
        read by the host's parser, or handed to its callback."""
        kind = item["kind"]
        if kind == "message":
            await emit(InboundMessage.model_validate(item["message"]))
            self._record_message()
        elif kind == "unparsed":
            await self._parsed(item["event"], item["own_pubkey"], emit)
        elif kind == "reaction":
            await self._called(self._on_event, "on_event", dict(item["reaction"]))
        elif kind == "owner_command":
            command, event = item["command"], item["event"]
            await self._called(self._on_owner_command, "on_owner_command", command, event)

    async def _parsed(self, event: dict[str, Any], own_pubkey: str, emit: EmitCallback) -> None:
        """Emits what the host's parser reads of an event handed unparsed."""
        parser = self._parser
        if parser is None:
            return
        parsed = parser(event, own_pubkey)
        if parsed is not None:
            await emit(parsed)
            self._record_message()

    async def _called(self, callback: Callable[..., Any] | None, named: str, *args: Any) -> None:
        """Hands `args` to `callback`, awaited where it is async; its
        exception logged as RoomKit's source logs it, named `named`."""
        if callback is None:
            return
        try:
            result = callback(*args)
            if inspect.isawaitable(result):
                await result
        except Exception:
            logger.exception("Buzz %s callback failed", named)


class Provider[S](RoomKitBuzzRelayProvider):
    """A RoomKit Buzz provider over the agent of a Buzz relay source the
    native module holds.

    Its name comes from the native provider, read once, when it is built. A
    vendor's class is one statement, which names its configuration::

        class VendorProvider(Provider[VendorSource], config=VendorConfig):
            ...
    """

    _configured_by: ClassVar[type[Config]]
    """The provider's configuration, which names its vendor."""

    def __init_subclass__(cls, *, config: type[Config] | None = None, **kwargs: Any) -> None:
        super().__init_subclass__(**kwargs)
        if config is None:
            if not hasattr(cls, "_configured_by"):
                raise TypeError("a Buzz provider's class names its configuration (config=...)")
            return
        cls._configured_by = config

    def __init__(self, source: S) -> None:
        """Build the provider that sends as the agent of ``source``, the
        source of the same provider. Its sends take the relay's HTTP
        bridge: they go through while the source connects again."""
        if (
            not isinstance(source, Source)
            or type(source)._configured_by is not type(self)._configured_by
        ):
            raise TypeError("source must be the source of the same provider")
        _process.enter()
        with failing_as_roomkit():
            native = source._native.provider()
        self._source = source
        self._native = native
        self._name = native.name

    @property
    def name(self) -> str:
        """The name RoomKit records the provider under: ``buzz``."""
        return self._name

    async def send(self, event: RoomEvent, to: str) -> ProviderResult:
        """Post ``event`` to the relay channel ``to`` (its UUID), as
        RoomKit's provider posts it: its text, a reply to the event its
        ``channel_data.thread_id`` names, where that is an event's id."""
        _process.start()
        given = await self._called(lambda: self._native.send(event.model_dump_json(), str(to)))
        return ProviderResult.model_validate_json(given)

    async def send_reaction(self, target_event_id: str, emoji: str) -> ProviderResult:
        """Add the reaction ``emoji`` to the relay event ``target_event_id``
        (kind 7)."""
        _process.start()
        target, said = str(target_event_id), str(emoji)
        given = await self._called(lambda: self._native.send_reaction(target, said))
        return ProviderResult.model_validate_json(given)

    async def remove_reaction(self, reaction_event_id: str) -> ProviderResult:
        """Retract the agent's reaction ``reaction_event_id`` (kind 5)."""
        _process.start()
        reaction = str(reaction_event_id)
        given = await self._called(lambda: self._native.remove_reaction(reaction))
        return ProviderResult.model_validate_json(given)

    async def _called(self, call: Callable[[], Awaitable[Sent]]) -> str:
        """What `call`, the native provider's call, gave, as JSON, once the
        warning RoomKit's provider logs of it is logged; what it raised in
        its place, raised. The call is made here: what the native provider
        refuses before it sends is RoomKit's error too."""
        with failing_as_roomkit():
            given, warning = await call()
            if warning is not None:
                provider_logger.warning("%s", warning)
            if isinstance(given, BaseException):
                raise given
        return given

    async def close(self) -> None:
        """Release what the provider holds: the relay connection stays the
        source's. It never raises: where nothing can be released any more,
        in a forked child or once the interpreter is exiting, it does
        nothing."""
        if _process.forked():
            return
        _process.start()
        try:
            await self._native.close()
        except RuntimeError:
            return


async def _taken(events: _native._Stream) -> str | None:
    """The next batch of `events`, awaited on a future of its own, which the
    native module does not hold. The native module holds the future its
    call settles until the call ends, which a stream's does once an event
    comes: through it, a start abandoned with its closed event loop, and its
    source, would outlive the host, and keep the agent connected."""
    asked = asyncio.ensure_future(events.next())
    waited: asyncio.Future[str | None] = asyncio.get_running_loop().create_future()
    waiting = weakref.ref(waited)

    def settled(asked: asyncio.Future[str | None]) -> None:
        waited = waiting()
        if waited is None or waited.done():
            return
        if asked.cancelled():
            waited.cancel()
        elif (error := asked.exception()) is not None:
            waited.set_exception(error)
        else:
            waited.set_result(asked.result())

    def cancelled(waited: asyncio.Future[str | None]) -> None:
        if waited.cancelled():
            asked.cancel()

    asked.add_done_callback(settled)
    waited.add_done_callback(cancelled)
    return await waited


def _running_loop() -> asyncio.AbstractEventLoop | None:
    """The event loop running in this thread, if one is."""
    try:
        return asyncio.get_running_loop()
    except RuntimeError:
        return None


def _read(vendor: str, reader: str, event: dict[str, Any], **arguments: Any) -> Any:
    """What the native reader `reader` of `vendor` gives of `event`, read
    from its JSON form."""
    _process.start()
    with failing_as_roomkit():
        read = _native.buzz_read(vendor, reader, json.dumps(event), **arguments)
    return json.loads(read)


def event_reader(vendor: str) -> Callable[..., InboundMessage | None]:
    """The vendor's ``parse_buzz_event(event, channel_id, *,
    own_pubkey=None, ignore_own=True)``."""

    def parse_buzz_event(
        event: dict[str, Any],
        channel_id: str,
        *,
        own_pubkey: str | None = None,
        ignore_own: bool = True,
    ) -> InboundMessage | None:
        """Read a relay chat event (kind 9) into an ``InboundMessage``:
        RoomKit's function of the same name. None for the agent's own,
        where ``ignore_own`` and ``own_pubkey`` is known, and for one whose
        content is empty. A content that is no text, or a creation time
        that is no number, raises ``ValueError``."""
        arguments = {"own_pubkey": own_pubkey, "ignore_own": ignore_own}
        parsed = _read(vendor, "parse_buzz_event", event, channel_id=channel_id, **arguments)
        return None if parsed is None else InboundMessage.model_validate(parsed)

    return parse_buzz_event


def parser_reader(vendor: str) -> Callable[..., BuzzMessageParser]:
    """The vendor's ``default_message_parser(channel_id, *,
    ignore_own=True)``."""
    read = event_reader(vendor)

    def default_message_parser(channel_id: str, *, ignore_own: bool = True) -> BuzzMessageParser:
        """A parser bound to ``channel_id`` and the ``ignore_own`` policy:
        RoomKit's function of the same name."""

        def parser(event: dict[str, Any], own_pubkey: str | None) -> InboundMessage | None:
            return read(event, channel_id, own_pubkey=own_pubkey, ignore_own=ignore_own)

        return parser

    return default_message_parser


def reaction_reader(vendor: str) -> Callable[[dict[str, Any]], dict[str, Any] | None]:
    """The vendor's ``parse_buzz_reaction(event)``."""

    def parse_buzz_reaction(event: dict[str, Any]) -> dict[str, Any] | None:
        """Read a reaction (kind 7) or its retraction (kind 5) into a flat
        dict: RoomKit's function of the same name. ``action`` is ``add`` or
        ``remove``; None for another kind, and for a reaction with no
        target."""
        return _read(vendor, "parse_buzz_reaction", event)

    return parse_buzz_reaction
