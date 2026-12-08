"""The package's Discord gateway and bot as RoomKit's source and provider
behave beyond the recorded cases: what they log where RoomKit's log, and
how the gateway's start and stop go, against a local fake of Discord's
gateway.
"""

from __future__ import annotations

import asyncio
import copy
import gc
import logging
import socket
import subprocess
import sys
import textwrap
import threading
import unittest
import weakref
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from typing import Any

from discord_gateway import DEADLINE, GatewayFake
from discord_replay import driven, event_of, fixture, replay_send, started
from fake_endpoint import Fake
from pydantic import ValidationError
from roomkit import RoomKit
from roomkit.channels import DiscordChannel
from roomkit.models.delivery import InboundMessage
from roomkit.models.event import TextContent
from roomkit.providers.ai import ProviderError
from roomkit.sources.base import SourceStatus
from roomkit.sources.discord import parse_discord_message as roomkit_parse_discord_message
from roomkit_providers.discord import bot

TOKEN = "placeholder-not-a-key"
# Far under the 5 seconds the gateway's stop waited for Discord's answer to
# its close, and over what a stop takes on a loaded machine.
STOP_DEADLINE = 1.0
# The loggers of RoomKit's source and provider, and of discord.py's client,
# which logs what a handler of RoomKit's source raises.
SOURCE_LOGGER = "roomkit.sources.discord"
PROVIDER_LOGGER = "roomkit.providers.discord"
CLIENT_LOGGER = "discord.client"


def case_named(cases: dict[str, Any], name: str) -> dict[str, Any]:
    return next(case for case in cases["cases"] if case["name"] == name)


class Arrivals:
    """What a started gateway emitted, awaited one by one."""

    def __init__(self) -> None:
        self.emitted: list[InboundMessage] = []
        self._arrived = asyncio.Event()

    async def emit(self, message: InboundMessage) -> None:
        self.emitted.append(message)
        self._arrived.set()

    async def first(self) -> InboundMessage:
        await asyncio.wait_for(self._arrived.wait(), DEADLINE)
        return self.emitted[0]


@asynccontextmanager
async def gateway_on(
    fake: GatewayFake | None = None, **arguments: Any
) -> AsyncIterator[tuple[bot.DiscordGateway, GatewayFake]]:
    """A gateway of the inbound cases' configuration, connecting to `fake`,
    or to a fake of its own that makes it ready."""
    inbound = fixture("inbound")
    made_known = case_named(inbound, "a_text_in_a_guild")["config"]["gateway"]
    async with Fake() as rest, fake or GatewayFake(inbound["session"], made_known) as served:
        built = bot.DiscordConfig(bot_token=TOKEN)
        gateway, _, _ = driven(built, served.url, rest.port, **arguments)
        yield gateway, served


class Statuses:
    """Each status a gateway's source is set to from now on, as RoomKit's
    kit hears them, awaited."""

    def __init__(self, gateway: bot.DiscordGateway) -> None:
        self.heard: list[SourceStatus] = []
        self._changed = asyncio.Event()
        gateway._watch_status(self._heard)

    def _heard(self, status: SourceStatus) -> None:
        self.heard.append(status)
        self._changed.set()

    async def reached(self, status: SourceStatus) -> None:
        async with asyncio.timeout(DEADLINE):
            while status not in self.heard:
                self._changed.clear()
                await self._changed.wait()


def frame_of(name: str) -> dict[str, Any]:
    """The dispatch of the inbound case `name`."""
    return case_named(fixture("inbound"), name)["request"]["frame"]


class HeldEnd:
    """A native gateway whose first stream of events holds its end until
    the test releases it: the start it was given to ends only then, after
    whatever the test did meanwhile. Its wait until connected, where
    `connected_held`, answers True once the test releases it; its stop,
    where `stop_held`, closes the connection once the test releases it."""

    def __init__(
        self, native: Any, *, connected_held: bool = False, stop_held: bool = False
    ) -> None:
        self._native = native
        self.release = asyncio.Event()
        # Set once the first stream ended, its end held.
        self.ended = asyncio.Event()
        self.restarted = asyncio.Event()
        self.connected_at = asyncio.Event()
        if not connected_held:
            self.connected_at.set()
        # Set once a stop is asked, and once the stop may close.
        self.stopping = asyncio.Event()
        self.stop_at = asyncio.Event()
        if not stop_held:
            self.stop_at.set()
        self._starts = 0

    def __getattr__(self, name: str) -> Any:
        return getattr(self._native, name)

    async def stop(self) -> None:
        self.stopping.set()
        await self.stop_at.wait()
        await self._native.stop()

    async def connected(self) -> bool:
        if self.connected_at.is_set():
            return await self._native.connected()
        await self.connected_at.wait()
        return True

    async def start(self) -> Any:
        events = await self._native.start()
        self._starts += 1
        if self._starts > 1:
            self.restarted.set()
            return events
        return _Held(events, self)


class _Held:
    def __init__(self, events: Any, held: HeldEnd) -> None:
        self._events = events
        self._held = held

    async def next(self) -> Any:
        batch = await self._events.next()
        if batch is None:
            self._held.ended.set()
            await self._held.release.wait()
        return batch

    def close(self) -> None:
        self._events.close()


class LifecycleTests(unittest.IsolatedAsyncioTestCase):
    # The source is CONNECTING from its start until the gateway's READY,
    # CONNECTED then, and STOPPED once stopped: never CONNECTED after.
    async def test_the_source_connects_on_ready(self) -> None:
        inbound = fixture("inbound")
        made_known = case_named(inbound, "a_text_in_a_guild")["config"]["gateway"]
        held = GatewayFake(inbound["session"], made_known, ready_held=True)
        async with gateway_on(held) as (gateway, fake):
            statuses = Statuses(gateway)
            running = asyncio.create_task(gateway.start(Arrivals().emit))
            await fake.asked()
            self.assertEqual(statuses.heard, [SourceStatus.CONNECTING])
            fake.send_ready()
            await statuses.reached(SourceStatus.CONNECTED)
            await gateway.stop()
            await asyncio.wait_for(running, DEADLINE)
            self.assertEqual(gateway.status, SourceStatus.STOPPED)
        self.assertEqual(statuses.heard, [SourceStatus.CONNECTING, SourceStatus.CONNECTED])

    # A gateway that gets connected once its source was stopped leaves the
    # source stopped.
    async def test_a_stopped_source_is_not_connected_after(self) -> None:
        async with gateway_on() as (gateway, _):
            held = HeldEnd(gateway._native, connected_held=True)
            gateway._native = held
            statuses = Statuses(gateway)
            running = asyncio.create_task(gateway.start(Arrivals().emit))
            await statuses.reached(SourceStatus.CONNECTING)
            await gateway.stop()
            await asyncio.wait_for(held.ended.wait(), DEADLINE)
            # The wait until connected answers first, then the start ends.
            held.connected_at.set()
            held.release.set()
            await asyncio.wait_for(running, DEADLINE)
            self.assertEqual(gateway.status, SourceStatus.STOPPED)
        self.assertEqual(statuses.heard, [SourceStatus.CONNECTING])

    # A start while another runs is refused with RoomKit's ProviderError,
    # and changes nothing: the running start stays connected.
    async def test_a_second_start_is_refused_and_changes_nothing(self) -> None:
        async with gateway_on() as (gateway, fake):
            statuses = Statuses(gateway)
            running = await started(gateway, Arrivals().emit, fake)
            await statuses.reached(SourceStatus.CONNECTED)
            with self.assertRaises(ProviderError) as raised:
                await gateway.start(Arrivals().emit)
            self.assertEqual(str(raised.exception), "discord: the gateway is started already")
            self.assertEqual(gateway.status, SourceStatus.CONNECTED)
            self.assertEqual(gateway._native.status, "connected")
            self.assertFalse(running.done())
            await gateway.stop()
            await asyncio.wait_for(running, DEADLINE)

    # A start stopped, then started again before the first start returned:
    # the first start's end leaves the new connection alone.
    async def test_a_start_after_a_stop_keeps_its_connection(self) -> None:
        async with gateway_on() as (gateway, fake):
            held = HeldEnd(gateway._native)
            gateway._native = held
            arrivals = Arrivals()
            first = await started(gateway, arrivals.emit, fake)
            await gateway.stop()
            second = asyncio.create_task(gateway.start(arrivals.emit))
            await asyncio.wait_for(held.restarted.wait(), DEADLINE)
            self.assertTrue(await asyncio.wait_for(held.connected(), DEADLINE))
            held.release.set()
            await asyncio.wait_for(first, DEADLINE)
            self.assertEqual(held.status, "connected")
            self.assertFalse(second.done())
            await fake.dispatch(frame_of("a_text_in_a_guild"))
            self.assertEqual((await arrivals.first()).content.body, "Hello, is my order shipped?")
            await gateway.stop()
            await asyncio.wait_for(second, DEADLINE)

    # A start cancelled closes the gateway's connection, as one that ends.
    async def test_a_cancelled_start_closes_the_connection(self) -> None:
        async with gateway_on() as (gateway, fake):
            statuses = Statuses(gateway)
            running = await started(gateway, Arrivals().emit, fake)
            # The source tells it connected on a task of its own: cancelled
            # before, it stays connecting, and its restart tells nothing new.
            await statuses.reached(SourceStatus.CONNECTED)
            running.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await asyncio.wait_for(running, DEADLINE)
            self.assertEqual(gateway._native.status, "stopped")
            # The gateway can be started again.
            statuses = Statuses(gateway)
            running = asyncio.create_task(gateway.start(Arrivals().emit))
            await statuses.reached(SourceStatus.CONNECTING)
            await statuses.reached(SourceStatus.CONNECTED)
            await gateway.stop()
            await asyncio.wait_for(running, DEADLINE)

    # A start the host did not keep, the gateway kept: asyncio holds a task
    # only weakly, the gateway holds its start, which reads on after a gc.
    async def test_a_start_the_host_did_not_keep_reads_on(self) -> None:
        arrivals: asyncio.Queue[InboundMessage] = asyncio.Queue()
        async with gateway_on() as (gateway, fake):
            running = weakref.ref(await started(gateway, arrivals.put, fake))
            # Once a message arrived, the start waits for the next.
            await fake.dispatch(frame_of("a_text_in_a_guild"))
            await asyncio.wait_for(arrivals.get(), DEADLINE)
            gc.collect()
            await fake.dispatch(frame_of("a_text_beyond_ascii"))
            await asyncio.wait_for(arrivals.get(), DEADLINE)
            await gateway.stop()
            start = running()
            assert start is not None
            await asyncio.wait_for(start, DEADLINE)

    # A stop cut before it closed the connection leaves the connection to
    # the start that owns it: a start meanwhile is refused and changes
    # nothing, and the owning start, cut in turn, closes it.
    async def test_a_cut_stop_leaves_the_connection_to_its_start(self) -> None:
        async with gateway_on() as (gateway, _):
            held = HeldEnd(gateway._native, stop_held=True)
            gateway._native = held
            statuses = Statuses(gateway)
            running = asyncio.create_task(gateway.start(Arrivals().emit))
            await statuses.reached(SourceStatus.CONNECTED)
            stopping = asyncio.create_task(gateway.stop())
            await asyncio.wait_for(held.stopping.wait(), DEADLINE)
            stopping.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await stopping
            with self.assertRaises(ProviderError):
                await gateway.start(Arrivals().emit)
            self.assertNotEqual(gateway.status, SourceStatus.ERROR)
            self.assertEqual(held.status, "connected")
            held.stop_at.set()
            running.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await asyncio.wait_for(running, DEADLINE)
            self.assertEqual(held.status, "stopped")

    # A kit closed with a grace that cuts the source's stop and its start
    # before the stop began, or with one the stop fits in, Discord leaving
    # its close unanswered: the gateway's connection is closed all the same.
    async def test_a_kit_closed_cutting_the_stop_closes_the_connection(self) -> None:
        inbound = fixture("inbound")
        made_known = case_named(inbound, "a_text_in_a_guild")["config"]["gateway"]
        for grace, unanswered in [(0, False), (0.05, True)]:
            with self.subTest(grace=grace):
                served = GatewayFake(inbound["session"], made_known, close_unanswered=unanswered)
                async with Fake() as rest, served as fake:
                    built = bot.DiscordConfig(bot_token=TOKEN)
                    gateway, provider, _ = driven(built, fake.url, rest.port)
                    kit = RoomKit(close_grace=grace)
                    kit.register_channel(DiscordChannel("discord", provider=provider))
                    await kit.attach_source("discord", gateway, auto_restart=False)
                    await fake.identified()
                    self.assertTrue(await asyncio.wait_for(gateway._native.connected(), DEADLINE))
                    await kit.close()
                    self.assertEqual(gateway._native.status, "stopped")
                    await fake.ended()

    # A stop does as RoomKit's (discord.py's close on aiohttp): it sends the
    # close RoomKit's stop sent as the fixture was captured (code 4000, its
    # reason empty), and ends the connection without waiting for Discord to
    # answer, while the gateway waits for its guilds and once it is
    # connected; asked during the wait, no ready line comes.
    async def test_a_stop_ends_the_connection_without_waiting_for_discord(self) -> None:
        inbound = fixture("inbound")
        made_known = case_named(inbound, "a_text_in_a_guild")["config"]["gateway"]
        python_s = inbound["session"]["stop_close"]
        # The wait for guilds outlasts the test where the stop comes in it.
        for connected, guild_ready in [(False, 60.0), (True, 0.01)]:
            with self.subTest(connected=connected):
                served = GatewayFake(inbound["session"], made_known, close_unanswered=True)
                async with Fake() as rest, served as fake:
                    built = bot.DiscordConfig(bot_token=TOKEN)
                    gateway, _, _ = driven(built, fake.url, rest.port, guild_ready=guild_ready)
                    statuses = Statuses(gateway)
                    with self.assertLogs("roomkit.sources.discord", "INFO") as logged:
                        running = asyncio.create_task(gateway.start(Arrivals().emit))
                        await fake.identified()
                        if connected:
                            await statuses.reached(SourceStatus.CONNECTED)
                        await asyncio.wait_for(gateway.stop(), STOP_DEADLINE)
                        await asyncio.wait_for(running, DEADLINE)
                        await fake.ended()
                    close = (python_s["code"], python_s["reason"].encode())
                    self.assertEqual(fake.closes, [close])
                    ready = [line for line in logged.output if "gateway ready" in line]
                    self.assertEqual(len(ready), 1 if connected else 0)
                    self.assertEqual(gateway.status, SourceStatus.STOPPED)
                    self.assertEqual(gateway._native.status, "stopped")

    # A stop while Discord cannot be reached returns at once: the gateway's
    # connection is refused, and it has none open to close.
    async def test_a_stop_with_no_connection_returns_at_once(self) -> None:
        with socket.socket() as closed:
            closed.bind(("127.0.0.1", 0))
            refused = f"ws://127.0.0.1:{closed.getsockname()[1]}"
        async with Fake() as rest:
            gateway, _, _ = driven(bot.DiscordConfig(bot_token=TOKEN), refused, rest.port)
            statuses = Statuses(gateway)
            running = asyncio.create_task(gateway.start(Arrivals().emit))
            await statuses.reached(SourceStatus.CONNECTING)
            loop = asyncio.get_running_loop()
            asked = loop.time()
            await gateway.stop()
            await asyncio.wait_for(running, DEADLINE)
            self.assertLess(loop.time() - asked, 1.0)
            self.assertEqual(gateway._native.status, "stopped")

    # Each message emitted is counted, as RoomKit's source counts it: read
    # by the default parser, or by a host's.
    async def test_each_message_emitted_is_counted(self) -> None:
        def parser(message: Any, bot_user_id: int | None) -> InboundMessage:
            body = TextContent(body=message.content)
            return InboundMessage(channel_id="discord", sender_id="1", content=body)

        for arguments in ({}, {"parser": parser}):
            with self.subTest(parser="parser" in arguments):
                async with gateway_on(**arguments) as (gateway, fake):
                    arrivals = Arrivals()
                    running = await started(gateway, arrivals.emit, fake)
                    await fake.dispatch(frame_of("a_text_in_a_guild"))
                    await arrivals.first()
                    await asyncio.sleep(0)
                    health = await gateway.healthcheck()
                    self.assertEqual(health.messages_received, 1)
                    self.assertIsNotNone(health.last_message_at)
                    await gateway.stop()
                    await asyncio.wait_for(running, DEADLINE)

    # An exception of a host's parser, or of on_event, is logged as
    # discord.py's client logs what a handler of RoomKit's source raises:
    # on its logger, as an error, naming the handler; the reading goes on.
    async def test_an_exception_of_a_handler_is_logged(self) -> None:
        def parser(message: Any, bot_user_id: int | None) -> InboundMessage:
            if message.content.startswith("Hello"):
                raise ValueError("the parser failed")
            return InboundMessage(
                channel_id="discord", sender_id="1", content=TextContent(body=message.content)
            )

        def on_event(event: dict[str, str]) -> None:
            raise ValueError("on_event failed")

        reaction = frame_of("a_reaction_added")
        async with gateway_on(parser=parser, on_event=on_event) as (gateway, fake):
            arrivals = Arrivals()
            running = await started(gateway, arrivals.emit, fake)
            with self.assertLogs(CLIENT_LOGGER, "ERROR") as logged:
                await fake.dispatch(frame_of("a_text_in_a_guild"))
                await fake.dispatch(reaction)
                await fake.dispatch(frame_of("a_text_beyond_ascii"))
                await arrivals.first()
                await asyncio.sleep(0)
            await gateway.stop()
            await asyncio.wait_for(running, DEADLINE)
        failures = [
            (record.levelname, record.getMessage(), str(record.exc_info[1]))
            for record in logged.records
            if record.exc_info
        ]
        expected = [
            ("ERROR", "Ignoring exception in on_message", "the parser failed"),
            ("ERROR", "Ignoring exception in on_raw_reaction_add", "on_event failed"),
        ]
        self.assertEqual(sorted(failures), expected)
        self.assertEqual(len(arrivals.emitted), 1)


class Served:
    """The fakes of the gateway and of the REST API, served by an event loop
    of their own, on a thread, which outlives the loops the test drives the
    gateway by. The fake gateway sends nothing where `silent`."""

    def __init__(self, *, silent: bool = False) -> None:
        self.loop = asyncio.new_event_loop()
        self._thread = threading.Thread(target=self.loop.run_forever, daemon=True)
        self._thread.start()
        inbound = fixture("inbound")
        made_known = case_named(inbound, "a_text_in_a_guild")["config"]["gateway"]
        self.rest = Fake()
        self.fake = GatewayFake(inbound["session"], made_known, silent=silent)
        self.run(self.rest.__aenter__())
        self.run(self.fake.__aenter__())

    def run(self, work: Any) -> Any:
        """Runs `work` on the fakes' loop, and returns what it gave."""
        return asyncio.run_coroutine_threadsafe(work, self.loop).result(DEADLINE + 1)

    async def awaited(self, work: Any) -> Any:
        """Awaits `work`, run on the fakes' loop, from another loop."""
        return await asyncio.wrap_future(asyncio.run_coroutine_threadsafe(work, self.loop))

    def gateway(self) -> bot.DiscordGateway:
        gateway, _, _ = driven(bot.DiscordConfig(bot_token=TOKEN), self.fake.url, self.rest.port)
        return gateway

    def close(self) -> None:
        self.run(self.fake.__aexit__(None, None, None))
        self.run(self.rest.__aexit__(None, None, None))
        self.loop.call_soon_threadsafe(self.loop.stop)
        self._thread.join(DEADLINE)
        self.loop.close()


def abandoned(loop: asyncio.AbstractEventLoop) -> None:
    """Closes `loop`, its tasks left pending: abandoned on purpose, their
    destruction pending is no news."""
    for task in asyncio.all_tasks(loop):
        task._log_destroy_pending = False  # type: ignore[attr-defined]
    loop.close()


class LoopTests(unittest.TestCase):
    # A gateway driven by one event loop, then by another, its start and its
    # stop taking turns in each: the second loop's stop waits its turn as
    # the first's did.
    def test_a_gateway_is_driven_by_one_loop_after_another(self) -> None:
        served = Served()
        self.addCleanup(served.close)
        gateway = served.gateway()

        async def contended() -> None:
            running = asyncio.create_task(gateway.start(Arrivals().emit))
            # The start takes its turn, then awaits the native start.
            await asyncio.sleep(0)
            await gateway.stop()
            await asyncio.wait_for(running, DEADLINE)

        for _ in range(2):
            asyncio.run(contended())
        self.assertEqual(gateway._native.status, "stopped")

    # A start abandoned with its event loop, the loop closed while the
    # gateway is connected, or still connecting to a gateway that sends
    # nothing, and the gateway dropped: the collector ends the gateway and
    # its connection, as nothing holds them any more.
    def test_a_gateway_dropped_with_its_closed_loop_ends_its_connection(self) -> None:
        for connected in (True, False):
            with self.subTest(connected=connected):
                served = Served(silent=not connected)
                self.addCleanup(served.close)
                gateway = served.gateway()
                loop = asyncio.new_event_loop()
                running = loop.run_until_complete(self._started(served, gateway, connected))
                abandoned(loop)
                del running, gateway
                gc.collect()
                served.run(served.fake.ended())

    @staticmethod
    async def _started(
        served: Served, gateway: bot.DiscordGateway, connected: bool
    ) -> asyncio.Task[None]:
        """`gateway`'s start: returned once it connected where `connected`,
        else once its connection to the silent gateway was upgraded."""
        running = asyncio.create_task(gateway.start(Arrivals().emit))
        if connected:
            await served.awaited(served.fake.identified())
            await asyncio.wait_for(gateway._native.connected(), DEADLINE)
        else:
            await served.awaited(served.fake.connected())
            # The native start may return after the connection was upgraded,
            # and holds the gateway until then: the start keeps its turn as
            # long.
            async with gateway._turn():
                pass
        return running

    # A start abandoned with its event loop, the loop closed or no longer
    # running while the start waits for the gateway, closes without an
    # error of its own, as the collector closes it at the interpreter's
    # exit; a stop on another loop closes the connection.
    def test_a_start_abandoned_with_its_loop_closes_quietly(self) -> None:
        for closed in (True, False):
            with self.subTest(closed=closed):
                with socket.socket() as unused:
                    unused.bind(("127.0.0.1", 0))
                    port = unused.getsockname()[1]
                config = bot.DiscordConfig(bot_token=TOKEN)
                gateway, _, _ = driven(config, f"ws://127.0.0.1:{port}", port)

                async def owned(gateway: bot.DiscordGateway = gateway) -> None:
                    # The start holds the turn until its native start
                    # returned, then waits for the gateway's events.
                    async with gateway._turn():
                        pass

                loop = asyncio.new_event_loop()
                start = loop.create_task(gateway.start(Arrivals().emit))
                loop.run_until_complete(owned())
                self.assertIsNotNone(gateway._running)
                # Abandoned on purpose: their destruction pending is no news.
                for task in asyncio.all_tasks(loop):
                    task._log_destroy_pending = False
                if closed:
                    loop.close()
                start.get_coro().close()
                loop.close()
                asyncio.run(gateway.stop())
                self.assertEqual(gateway._native.status, "stopped")


def run(script: str) -> subprocess.CompletedProcess[str]:
    """`script` run in a new interpreter, after a send of the bot: the
    process's first call into the native module."""
    prelude = textwrap.dedent("""
        import asyncio, os, warnings
        from roomkit.models.enums import ChannelType
        from roomkit.models.event import EventSource, RoomEvent, TextContent
        from roomkit.sources.base import SourceStatus
        from roomkit_providers.discord import bot

        warnings.filterwarnings("ignore", category=DeprecationWarning)
        source = EventSource(channel_id="agent", channel_type=ChannelType.AI)
        event = RoomEvent(room_id="room-1", source=source, content=TextContent(body="Hello"))
        gateway = bot.DiscordGateway(bot.DiscordConfig(bot_token="placeholder-not-a-key"))
        provider = bot.DiscordBot(gateway)
        asyncio.run(provider.send(event, "1"))

        async def emit(message):
            pass
    """)
    return subprocess.run(
        [sys.executable, "-X", "faulthandler", "-I", "-c", prelude + textwrap.dedent(script)],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )


class ForkTests(unittest.TestCase):
    # A child forked after its parent's first call starts no gateway, sends
    # nothing, builds no gateway and reads nothing of the native gateway,
    # each refused with RuntimeError: the source's status stays as it was,
    # its stop and the bot's close do nothing.
    def test_a_forked_child_starts_and_sends_nothing(self) -> None:
        result = run("""
            pid = os.fork()
            if pid == 0:
                refused = 0
                for call in (lambda: asyncio.run(gateway.start(emit)),
                             lambda: asyncio.run(provider.send(event, "1")),
                             lambda: bot.DiscordGateway(bot.DiscordConfig(bot_token="x")),
                             lambda: gateway._native.status,
                             lambda: gateway._native.error):
                    try:
                        call()
                    except RuntimeError:
                        refused += 1
                unchanged = gateway.status == SourceStatus.STOPPED
                stopped = asyncio.run(gateway.stop()) is None
                quiet = stopped and asyncio.run(provider.close()) is None
                os._exit(0 if refused == 5 and unchanged and quiet else 7)
            _, status = os.waitpid(pid, 0)
            print("child:", os.waitstatus_to_exitcode(status))
        """)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("child: 0", result.stdout)


class ReadingTests(unittest.IsolatedAsyncioTestCase):
    # A reply whose reference names the message 0 is handed to a host's
    # parser with that id, as discord.py hands it; RoomKit's default parser
    # reads it as no reply.
    async def test_a_reference_of_0_is_handed_as_0(self) -> None:
        reply = copy.deepcopy(frame_of("a_reply"))
        reply["d"]["message_reference"]["message_id"] = "0"
        handed: list[Any] = []

        def parser(message: Any, bot_user_id: int | None) -> InboundMessage | None:
            handed.append(message)
            return bot.parse_discord_message(message, "discord", bot_user_id=bot_user_id)

        arrivals = Arrivals()
        async with gateway_on(parser=parser) as (gateway, fake):
            running = await started(gateway, arrivals.emit, fake)
            await fake.dispatch(reply)
            read = await arrivals.first()
            await gateway.stop()
            await asyncio.wait_for(running, DEADLINE)
        self.assertEqual(handed[0].reference.message_id, 0)
        self.assertIsNone(read.thread_id)


class StopFails:
    """A native gateway whose stop raises."""

    def __init__(self, native: Any) -> None:
        self.native = native

    def __getattr__(self, name: str) -> Any:
        return getattr(self.native, name)

    async def stop(self) -> None:
        raise RuntimeError("the stop failed")


class LoggedTests(unittest.IsolatedAsyncioTestCase):
    # Each line RoomKit's source logs, on its logger, at its level, in its
    # words, in its order: ready, after READY and its guilds; a close of a
    # stop that fails; stopped. A close that fails as a start ends logs
    # nothing, as RoomKit's start suppresses what its close raises.
    async def test_each_line_is_roomkit_s(self) -> None:
        async with gateway_on() as (gateway, fake):
            arrivals = Arrivals()
            with self.assertLogs(SOURCE_LOGGER, "DEBUG") as logged:
                running = await started(gateway, arrivals.emit, fake)
                # The ready line comes before the message on the stream.
                await fake.dispatch(frame_of("a_text_in_a_guild"))
                await arrivals.first()
                native = gateway._native
                gateway._native = StopFails(native)
                running.cancel()
                with self.assertRaises(asyncio.CancelledError):
                    await asyncio.wait_for(running, DEADLINE)
                await gateway.stop()
                gateway._native = native
            await gateway.stop()
        lines = [(record.levelname, record.getMessage()) for record in logged.records]
        expected = [
            ("INFO", "Discord gateway ready as roomkit-bot in 1 server(s): RoomKit"),
            ("DEBUG", "Error closing Discord client"),
            ("INFO", "Discord source stopped"),
        ]
        self.assertEqual(lines, expected)

    # A message whose first attachment RoomKit's MediaContent refuses makes
    # RoomKit's default parser raise, which discord.py's client logs as an
    # error of the handler; nothing of it is emitted. The error is the one
    # RoomKit's parser raises of the message, its model's ValidationError.
    async def test_a_refused_first_attachment_is_logged_as_an_error(self) -> None:
        def roomkit_s(message: Any, bot_user_id: int | None) -> InboundMessage | None:
            return roomkit_parse_discord_message(message, "discord", bot_user_id=bot_user_id)

        raised = {}
        for parser in (None, roomkit_s):
            with self.subTest(parser=parser and "RoomKit's"):
                [record] = await self._refused_first_attachment(parser)
                self.assertEqual(record.getMessage(), "Ignoring exception in on_message")
                assert record.exc_info is not None
                raised[parser] = record.exc_info[1]
        self.assertIsInstance(raised[None], ValidationError)
        self.assertEqual(str(raised[None]), str(raised[roomkit_s]))

    async def _refused_first_attachment(self, parser: Any) -> list[logging.LogRecord]:
        """What discord.py's client logs of a message whose first attachment
        RoomKit's model refuses, read by `parser`, or by the default one;
        checked that only the next message is emitted."""
        inbound = fixture("inbound")
        picture = case_named(inbound, "a_picture_and_its_text")
        text = case_named(inbound, "a_text_in_a_guild")
        refused = copy.deepcopy(picture["request"]["frame"])
        refused["d"]["attachments"][0]["url"] = "ftp://cdn.example/a.png"
        arrivals = Arrivals()
        built = bot.DiscordConfig(bot_token=TOKEN)
        async with (
            Fake() as rest,
            GatewayFake(inbound["session"], picture["config"]["gateway"]) as fake,
        ):
            gateway, _, _ = driven(built, fake.url, rest.port, parser=parser)
            running = await started(gateway, arrivals.emit, fake)
            with self.assertLogs(CLIENT_LOGGER, "ERROR") as logged:
                await fake.dispatch(refused)
                await fake.dispatch(text["request"]["frame"])
                read = await arrivals.first()
            await gateway.stop()
            await asyncio.wait_for(running, DEADLINE)
        self.assertEqual(read.content.body, "Hello, is my order shipped?")
        self.assertEqual(len(arrivals.emitted), 1)
        return logged.records

    # A send Discord refuses, or that gets no answer, is logged as RoomKit's
    # provider logs it: a warning, of the channel's lookup or of the send,
    # in discord.py's or aiohttp's words, which a timeout has none of. A
    # send refused before any request, or of a channel that takes no
    # message, logs nothing.
    async def test_a_refused_send_is_logged_as_roomkit_logs_it(self) -> None:
        sends = fixture()
        warned = {
            "a_send_forbidden": "Discord send failed: 403 Forbidden (error code: 50013): "
            "Missing Permissions",
            "a_channel_read_unavailable": "Discord channel lookup failed: 503 Service "
            "Unavailable (error code: 0): upstream connect error",
            "the_connection_lost": "Discord send failed: Server disconnected",
            "the_read_timed_out": "Discord send failed: ",
            "the_channel_read_lost": "Discord channel lookup failed: Server disconnected",
            "the_channel_read_timed_out": "Discord channel lookup failed: ",
            "the_connection_reset": "Discord send failed: [Errno 104] Connection reset by peer",
            "the_channel_read_cut": "Discord channel lookup failed: Response payload is not "
            "completed: <TransferEncodingError: 400, message='Not enough data to satisfy "
            "transfer length header.'>",
        }
        async with Fake() as fake:
            for name, warning in warned.items():
                with self.subTest(name), self.assertLogs(PROVIDER_LOGGER, "WARNING") as logged:
                    await replay_send(case_named(sends, name), sends["session"], fake)
                self.assertEqual([record.getMessage() for record in logged.records], [warning])
            quiet = ("an_unknown_channel", "a_source_never_started", "a_category")
            for name in (*quiet, "a_data_uri_that_does_not_decode"):
                with self.subTest(name), self.assertNoLogs(PROVIDER_LOGGER, "WARNING"):
                    await replay_send(case_named(sends, name), sends["session"], fake)


class ProviderTests(unittest.IsolatedAsyncioTestCase):
    # An event the native bot refuses before it sends (an index or a chain
    # depth past 64 bits) raises RoomKit's ProviderError, as every failure
    # of the bot does: never the package's own exception.
    async def test_an_event_the_bot_refuses_raises_roomkit_s_error(self) -> None:
        provider = bot.DiscordBot(bot.DiscordGateway(bot.DiscordConfig(bot_token=TOKEN)))
        event = event_of({"type": "text", "body": "Hello"}, None)
        for past in ({"index": 2**64}, {"chain_depth": 2**64}):
            with self.subTest(past), self.assertRaises(ProviderError) as raised:
                await provider.send(event.model_copy(update=past), "1")
            self.assertIs(type(raised.exception), ProviderError)
            self.assertIn("the event does not read", str(raised.exception))
        await provider.close()

    # A reaction's id that is no Discord id raises ValueError in RoomKit's
    # words, `not a Discord id: {value!r}`, on the value as the caller gave
    # it: an int named as an int, a text as a text, one of a lone surrogate
    # too, the channel's before the message's.
    async def test_a_reaction_s_id_is_refused_in_the_caller_s_value(self) -> None:
        provider = bot.DiscordBot(bot.DiscordGateway(bot.DiscordConfig(bot_token=TOKEN)))
        channel = "1300000000000000111"
        refused = [
            ((-5, "1"), "not a Discord id: -5"),
            (("-5", "1"), "not a Discord id: '-5'"),
            ((channel, -5), "not a Discord id: -5"),
            ((channel, "-5"), "not a Discord id: '-5'"),
            ((-5, "-5"), "not a Discord id: -5"),
            ((2**64, "1"), "not a Discord id: 18446744073709551616"),
            ((None, "1"), "not a Discord id: None"),
            (("\ud800", "1"), "not a Discord id: '\\ud800'"),
            ((channel, "1\ud800"), "not a Discord id: '1\\ud800'"),
            (("abc", "\ud800"), "not a Discord id: 'abc'"),
            (("?", "\ud800"), "not a Discord id: '?'"),
        ]
        for (channel_id, message_id), said in refused:
            with self.subTest(said, channel_id=channel_id, message_id=message_id):
                with self.assertRaises(ValueError) as raised:
                    await provider.send_reaction(channel_id, message_id, "👍")  # type: ignore[arg-type]
                self.assertIs(type(raised.exception), ValueError)
                self.assertEqual(str(raised.exception), said)
        await provider.close()


if __name__ == "__main__":
    unittest.main()
