"""The package's Buzz relay source through its life, against a local fake of
a relay that answers whatever comes (``buzz_relay.LiveRelay``): who owns
the connection while starts and stops take turns, what a stop cut and a
start cancelled leave behind, the words of a failure of the host, held to
RoomKit's own, a source driven by one event loop after another or
abandoned with its loop, and a forked child."""

from __future__ import annotations

import ast
import asyncio
import copy
import gc
import http.client
import inspect
import subprocess
import sys
import textwrap
import threading
import unittest
import weakref
from collections.abc import Callable
from types import ModuleType
from typing import Any
from urllib.parse import urlsplit

from buzz_relay import KIND_PRESENCE, LiveRelay
from buzz_replay import fixture
from roomkit import RoomKit
from roomkit.channels import BuzzChannel
from roomkit.models.delivery import InboundMessage
from roomkit.providers import _url_refusal as roomkit_url_refusal
from roomkit.providers import utils as roomkit_utils
from roomkit.providers.ai import ProviderError
from roomkit.sources.base import SourceStatus
from roomkit.sources.buzz import _failure_text as roomkit_failure_text
from roomkit_providers.buzz import _url_refusal
from roomkit_providers.buzz._failure import failure_text
from roomkit_providers.buzz.relay import Buzz, BuzzConfig, BuzzRelay

try:
    from websockets.exceptions import InvalidProxy, InvalidURI, SecurityError
except ImportError:  # websockets comes with buzzkit, not with this package
    InvalidProxy = InvalidURI = SecurityError = None  # type: ignore[assignment,misc]
try:
    import httpx2
except ImportError:  # RoomKit installs it only after 0.118
    httpx2 = None  # type: ignore[assignment]

# The agent's key of the capture: a fixed test key, no one's.
KEY = "704a811c0ff7b229a1eff7c93f1ee8bc56df68bef79381b079d24f45b582d0f7"
CHANNEL = "6f1c2b9e-4d3a-4f5b-8c7d-0e1f2a3b4c5d"
# How long a test waits for what it expects before it fails.
DEADLINE = 10.0

# The URLs RoomKit's tests of its masking name (RMK-2391): a proxy's and a
# relay's, a configuration's relay URL among them, with user information or
# none, and with no host, where a password cannot be told from an address.
MASKED_URLS = [
    "http://user:secret@127.0.0.1:9/path",
    "http://secret@127.0.0.1:9",
    "user:secret@proxy.local:3128",
    "http://user:se/secret@proxy.local:3128",
    "http://user:se\tcret@proxy.local:3128/p",
    "user:secret://x@proxy.local:3128",
    "http://u:a@secret@proxy.local:3128",
    "proxy.local:3128",
    "ws://user:secret@relay.local/#f",
    "wss://user:se#secret@relay.local",
    "wss://relay.local#f",
    "wss://user:secret@relay.example/r",
    "wss://relay.example:7443/a@b",
    "ws://127.0.0.1:7777/p?q=1",
    "wss://u:p@h:x/y",
    # No host: written *** where the password can be read as one...
    "http://user:se/secret",
    "http://user:s3cr/et",
    "user:secret",
    "user:s3cret",
    "user:secret://x",
    "user:12/secret",
    "user:12?secret",
    "wss://user:secret#f",
    "wss://user:s3cret#f",
    # ...and where its head reads as a port then a path, which an address
    # with a port and a path cannot be told from...
    "http://user:12/s3cret",
    "http://user:/s3cret",
    "http://user:12?s3cret",
    "http://:12/s3cret",
    "wss://user:12/s3cret#f",
    "http://proxy:8080/x",
    "http://[::1]:8080/x",
    "ws://[::1]:7777/relay#f",
    # ...and kept where it can only be an address, the ":" of an IPv6
    # address in brackets no port's.
    "http://proxy:8080/",
    "http://proxy/x",
    "http://[::1]/x",
    "ws://[::1]/relay#f",
]
# The proxies RoomKit's tests have an HTTP client refuse (RMK-2384,
# RMK-2391), each refusal repeating a piece of the URL, of the password.
REFUSED_PROXIES = [
    "http://user:s3cr/et@proxy.example:3128",
    "http://proxy.example:s3'cr",
    "http://user:pw@1.2.3.999:3128",
    "http://user:pw@[s3cr::zz]:3128",
    "http://user:pw@s3cr\u00e9t\u200d\u0301.example:3128",
    "http://user:s3cr\tet@proxy.example:3128",
    "ftp://user:s3cr@proxy.example:3128",
    "ftp://user:12/cr3t@proxy.example:3128",
    "ftp://user:12#cr3t@proxy.example:3128",
    "ftp://user:12?cr3t@proxy.example:3128",
    "ftp://user:/cr3t@proxy.example:3128",
    "user:pa://cr3t@proxy.example:3128",
    "ftp://us'er:12/cr3t@proxy.example:3128",
]
# The URLs urllib refuses by naming their authority, or their port.
URLLIB_REFUSED = [
    "wss://user:se'cret\uff20x@relay.local",
    "http://user:se'c\uff1aret@proxy.local:3128",
    "wss://user:se\uff20cret@relay.local\\",
    "http://user:se\uff20cret@proxy.local:3128",
    "http://user:s3cret@proxy:s3cr",
]


def refusal(read: Callable[[], object]) -> Exception:
    """What `read` raises: a URL parser's own refusal."""
    try:
        read()
    except Exception as refused:
        return refused
    raise AssertionError("the parser took the URL")


def parsers_refusals() -> list[Exception]:
    """The refusals of `URLLIB_REFUSED` and `REFUSED_PROXIES` as the parsers
    raise them: urllib's, http.client's and, where RoomKit installs it,
    httpx2's."""
    refusals = [refusal(lambda url=url: urlsplit(url).port) for url in URLLIB_REFUSED]
    refusals.append(refusal(lambda: http.client.HTTPConnection("proxy.example:s3cr")))
    if httpx2 is not None:
        refusals += [
            refusal(lambda url=url: httpx2.AsyncClient(proxy=url)) for url in REFUSED_PROXIES
        ]
        refusals.append(refusal(lambda: httpx2.URL("http://proxy.example", host="s3cr\tet")))
    return refusals


def said(value: object) -> object:
    """`value`, an exception as its class and its words: two copies of one
    refusal compare equal."""
    return (type(value), str(value)) if isinstance(value, Exception) else value


def definitions(module: ModuleType) -> dict[str, str]:
    """What `module` defines at its top, each name as the syntax tree of its
    code, docstrings left out: the code of two modules compares equal name by
    name, whatever their comments and docstrings say."""
    found: dict[str, str] = {}
    for node in ast.parse(inspect.getsource(module)).body:
        if isinstance(node, ast.FunctionDef | ast.AsyncFunctionDef):
            if ast.get_docstring(node) is not None:
                node.body = node.body[1:]
            found[node.name] = ast.dump(node)
        elif isinstance(node, ast.Assign | ast.AnnAssign):
            targets = node.targets if isinstance(node, ast.Assign) else [node.target]
            for target in targets:
                if isinstance(target, ast.Name):
                    found[target.id] = ast.dump(node)
    return found


def source_on(url: str, **arguments: Any) -> BuzzRelay:
    """The package's source of the agent, on the relay at `url`."""
    config = BuzzConfig(relay_url=url, private_key=KEY)
    return BuzzRelay(config, relay_channel_id=CHANNEL, **arguments)


def a_message() -> dict[str, Any]:
    """A chat message the capture recorded, signed by someone else than the
    agent: its signature verifies, and RoomKit's parser reads it."""
    case = next(case for case in fixture("inbound")["cases"] if case["name"] == "a_message")
    return copy.deepcopy(case["request"]["attempts"][0]["live"][0])


class Statuses:
    """Each status the source tells, with its error, in order."""

    def __init__(self, source: BuzzRelay) -> None:
        self.heard: list[tuple[SourceStatus, str | None]] = []
        self._changed = asyncio.Event()
        self._source = source
        source._watch_status(self._told)

    def _told(self, status: SourceStatus) -> None:
        self.heard.append((status, self._source._error))
        self._changed.set()

    async def reached(self, status: SourceStatus) -> str | None:
        """Returns once the source told `status`: its error."""

        async def told() -> str | None:
            while True:
                for heard, error in self.heard:
                    if heard == status:
                        return error
                self._changed.clear()
                await self._changed.wait()

        return await asyncio.wait_for(told(), DEADLINE)


class Held:
    """The native source of a package's source, which the test holds where
    it says: its first stream's end, until the source starts again, so that
    the first start ends while the second waits for its native start; its
    first stream's events, until the test lets them through (`flowing`);
    its next start, once the native start returned, until the start is
    cancelled (`start_held`); or its next start refused (`refused`)."""

    def __init__(self, native: Any, *, flowing: bool = True) -> None:
        self._native = native
        self.flowing = asyncio.Event()
        if flowing:
            self.flowing.set()
        # Set once the first stream's end is held; released by a new start.
        self.ended = asyncio.Event()
        self.release = asyncio.Event()
        # Set once the first start closed its stream, its end released.
        self.closed = asyncio.Event()
        # Set once a batch waits for the events to flow.
        self.waiting = asyncio.Event()
        self.started = asyncio.Event()
        self.start_held = False
        self.refused: Exception | None = None
        self._starts = 0

    def __getattr__(self, name: str) -> Any:
        return getattr(self._native, name)

    async def start(self) -> Any:
        self._starts += 1
        if self.refused is not None:
            raise self.refused
        if self._starts > 1:
            # The first start's events end now, while this one starts: it
            # ends before this start returns.
            self.release.set()
            await self.closed.wait()
        events, turns = await self._native.start()
        self.started.set()
        if self.start_held:
            await asyncio.Future()
        return (_HeldStream(events, self) if self._starts == 1 else events), turns


class _HeldStream:
    def __init__(self, events: Any, held: Held) -> None:
        self._events = events
        self._held = held

    async def next(self) -> Any:
        batch = await self._events.next()
        if batch is None:
            self._held.ended.set()
            await self._held.release.wait()
        elif not self._held.flowing.is_set():
            self._held.waiting.set()
            await self._held.flowing.wait()
        return batch

    def close(self) -> None:
        self._events.close()
        self._held.closed.set()


async def nothing(message: InboundMessage) -> None:
    pass


class LifecycleTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self.relay = await self.enterAsyncContext(LiveRelay())

    # A start right after a stop, whose native start waits while the first
    # start ends: the first start's end leaves the new connection alone,
    # which stays connected and reads what comes.
    async def test_a_start_right_after_a_stop_keeps_its_connection(self) -> None:
        source = source_on(self.relay.url)
        held = Held(source._native)
        source._native = held
        arrivals: list[InboundMessage] = []
        arrived = asyncio.Event()

        async def emit(message: InboundMessage) -> None:
            arrivals.append(message)
            arrived.set()

        first = asyncio.create_task(source.start(emit))
        await asyncio.wait_for(self.relay.until(lambda: self.relay.subscribed(1)), DEADLINE)
        await source.stop()
        await asyncio.wait_for(held.ended.wait(), DEADLINE)
        statuses = Statuses(source)
        second = asyncio.create_task(source.start(emit))
        await asyncio.wait_for(first, DEADLINE)
        await statuses.reached(SourceStatus.CONNECTED)
        await asyncio.wait_for(self.relay.until(lambda: self.relay.subscribed(2)), DEADLINE)
        self.assertFalse(second.done())
        await self.relay.push(a_message())
        await asyncio.wait_for(arrived.wait(), DEADLINE)
        self.assertEqual(arrivals[0].content.body, "Hello, is my order shipped?")
        self.assertEqual(source.status, SourceStatus.CONNECTED)
        await source.stop()
        await asyncio.wait_for(second, DEADLINE)
        self.assertEqual(source.status, SourceStatus.STOPPED)

    # A start the host did not keep, the source kept: asyncio holds a task
    # only weakly, the source holds its start, which reads on after a gc,
    # and stops when asked.
    async def test_a_start_the_host_did_not_keep_reads_on(self) -> None:
        source = source_on(self.relay.url)
        arrivals: list[InboundMessage] = []
        arrived = asyncio.Event()

        async def emit(message: InboundMessage) -> None:
            arrivals.append(message)
            arrived.set()

        statuses = Statuses(source)
        running = weakref.ref(asyncio.create_task(source.start(emit)))
        # Once subscribed and connected, the start waits for the next event.
        await asyncio.wait_for(self.relay.until(lambda: self.relay.subscribed(1)), DEADLINE)
        await statuses.reached(SourceStatus.CONNECTED)
        gc.collect()
        await self.relay.push(a_message())
        await asyncio.wait_for(arrived.wait(), DEADLINE)
        self.assertEqual(arrivals[0].content.body, "Hello, is my order shipped?")
        await asyncio.wait_for(source.stop(), DEADLINE)
        start = running()
        assert start is not None
        await asyncio.wait_for(start, DEADLINE)
        self.assertEqual(source.status, SourceStatus.STOPPED)

    # A status the native source handed before a stop, read after it: the
    # stop's STOPPED is the last status the source says, as RoomKit's.
    async def test_a_stopped_source_says_no_status_after(self) -> None:
        source = source_on(self.relay.url)
        held = Held(source._native, flowing=False)
        source._native = held
        statuses = Statuses(source)
        running = asyncio.create_task(source.start(nothing))
        await asyncio.wait_for(self.relay.until(lambda: self.relay.subscribed(1)), DEADLINE)
        await asyncio.wait_for(held.waiting.wait(), DEADLINE)
        await source.stop()
        held.flowing.set()
        held.release.set()
        await asyncio.wait_for(running, DEADLINE)
        self.assertEqual(statuses.heard, [(SourceStatus.CONNECTING, None)])
        self.assertEqual(source.status, SourceStatus.STOPPED)

    # A start cancelled once the native source started, before it said so,
    # closes the connection, as RoomKit's cancelled start closes its client:
    # no goodbye.
    async def test_a_start_cancelled_as_it_connects_closes_the_connection(self) -> None:
        source = source_on(self.relay.url)
        held = Held(source._native)
        held.start_held = True
        source._native = held
        running = asyncio.create_task(source.start(nothing))
        await asyncio.wait_for(self.relay.until(lambda: self.relay.subscribed(1)), DEADLINE)
        running.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await running
        await asyncio.wait_for(self.relay.until(lambda: self.relay.ended(1)), DEADLINE)
        connection = self.relay.connections[0]
        self.assertEqual(connection["ended"], {"client closes": 1000})
        published = [said[1]["content"] for said in connection["said"] if said[0] == "EVENT"]
        self.assertNotIn("offline", published)

    # A start the native source refuses stands in error, in the refusal's
    # words, and leaves the source to the next start.
    async def test_a_start_the_native_source_refuses_stands_in_error(self) -> None:
        source = source_on(self.relay.url)
        native = source._native
        held = Held(native)
        held.refused = ProviderError("buzz: the source is started already", provider="buzz")
        source._native = held
        with self.assertRaises(ProviderError):
            await source.start(nothing)
        self.assertEqual(source.status, SourceStatus.ERROR)
        health = await source.healthcheck()
        self.assertEqual(health.error, "buzz: the source is started already")
        source._native = native
        statuses = Statuses(source)
        running = asyncio.create_task(source.start(nothing))
        await statuses.reached(SourceStatus.CONNECTED)
        await source.stop()
        await asyncio.wait_for(running, DEADLINE)

    # The native source's stop begins at the call, before its awaitable is
    # awaited: cancelled at once, it still says the agent's goodbye and
    # closes the connection with 1000, as RoomKit's stop closes its client
    # however it ends.
    async def test_a_native_stop_cancelled_at_once_says_the_goodbye(self) -> None:
        source = source_on(self.relay.url)
        statuses = Statuses(source)
        running = asyncio.create_task(source.start(nothing))
        await statuses.reached(SourceStatus.CONNECTED)
        stopping = source._native.stop()
        self.assertEqual(source._native.status, "stopped")
        stopping.cancel()
        await asyncio.wait_for(self.relay.until(lambda: self.relay.ended(1)), DEADLINE)
        connection = self.relay.connections[0]
        presences = [
            said[1]["content"]
            for said in connection["said"]
            if said[0] == "EVENT" and said[1]["kind"] == KIND_PRESENCE
        ]
        self.assertEqual(presences[-1], "offline")
        self.assertEqual(connection["ended"], {"client closes": 1000})
        await asyncio.wait_for(running, DEADLINE)

    # A kit closed with no grace cuts the source's stop during its goodbye,
    # the relay never answering the agent's presence: the rest of the
    # goodbye is skipped, the subscription ended and the connection closed
    # with 1000 before the kit's close returns, as RoomKit's cut stop
    # closes its client before its cancellation goes on. A process that
    # exits then leaves no connection to drop.
    async def test_a_kit_closed_cutting_the_stop_closes_before_it_returns(self) -> None:
        async with LiveRelay(answers_presence=False) as relay:
            source = source_on(relay.url)
            kit = RoomKit(close_grace=0)
            kit.register_channel(BuzzChannel("buzz", provider=Buzz(source)))
            await kit.attach_source("buzz", source)

            def announced() -> bool:
                said = relay.connections[0]["said"] if relay.connections else []
                return relay.subscribed(1) and any(
                    frame[0] == "EVENT" and frame[1]["kind"] == KIND_PRESENCE for frame in said
                )

            await asyncio.wait_for(relay.until(announced), DEADLINE)
            await kit.close()
            self.assertTrue(relay.ended(1), "the connection is open after the kit closed")
            connection = relay.connections[0]
            self.assertEqual(connection["said"][-1][0], "CLOSE")
            self.assertEqual(connection["ended"], {"client closes": 1000})

    # What the host's emit or parser raised fails the connection in
    # RoomKit's words of a failure: a URL's user information left out, and
    # the piece of a URL urllib cannot read masked, in the source's error
    # and in its log.
    async def test_a_failure_of_the_host_is_worded_as_roomkit_s(self) -> None:
        secret = "placeholder-not-a-password"

        async def emit(message: InboundMessage) -> None:
            raise RuntimeError(f"store at postgresql://bob:{secret}@db.example/rooms refused it")

        def parser(event: dict[str, Any], own_pubkey: str | None) -> InboundMessage | None:
            raise ValueError(f"Port could not be cast to integer value as '{secret}'")

        for given, expected in [
            ({"emit": emit}, "store at postgresql://db.example/rooms refused it"),
            (
                {"emit": nothing, "parser": parser},
                "Port could not be cast to integer value as '***'",
            ),
        ]:
            with self.subTest(expected=expected):
                async with LiveRelay() as relay:
                    parsing = {"parser": given["parser"]} if "parser" in given else {}
                    source = source_on(relay.url, **parsing)
                    statuses = Statuses(source)
                    with self.assertLogs("roomkit.sources.buzz", "WARNING") as logged:
                        running = asyncio.create_task(source.start(given["emit"]))
                        await asyncio.wait_for(relay.until(lambda: relay.subscribed(1)), DEADLINE)
                        await relay.push(a_message())
                        error = await statuses.reached(SourceStatus.ERROR)
                        await source.stop()
                        await asyncio.wait_for(running, DEADLINE)
                self.assertEqual(error, expected)
                self.assertIn(f"Buzz source buzz error: {expected}", logged.output[0])
                self.assertNotIn(secret, "\n".join(logged.output))


class FailureWordsTests(unittest.TestCase):
    """The package's words of a failure are RoomKit's source's, as its own
    private ``_failure_text`` writes them in the RoomKit installed, and its
    copy of the rule (``_url_refusal``) is RoomKit's private one: a change
    there turns these red until the package's copy follows."""

    def assert_worded_as_roomkit(self, failures: list[Exception]) -> None:
        for failure in failures:
            with self.subTest(failure=repr(failure)):
                self.assertEqual(failure_text(failure), roomkit_failure_text(failure))

    def test_a_failure_is_worded_as_roomkit_s(self) -> None:
        self.assert_worded_as_roomkit(
            [
                RuntimeError("cannot follow the redirect to wss://user:s3cret@other.example/r"),
                RuntimeError("store at postgresql://bob:hunter2@db.example/rooms refused it"),
                ValueError("Port could not be cast to integer value as 'se'"),
                ValueError(
                    "netloc 'user:p\uff20ss@relay.local' contains invalid characters "
                    "under NFKC normalization"
                ),
                ConnectionRefusedError("connection refused"),
                TimeoutError(),
                # A parser's refusal in another failure's words: its pieces
                # are masked before the URLs' user information, or a password
                # holding "://" leaves its head ("user:pa").
                RuntimeError(
                    "emit failed: Unknown scheme for proxy URL "
                    "URL('user:pa://cr3t@proxy.example:3128')"
                ),
                *parsers_refusals(),
            ]
        )

    @unittest.skipIf(InvalidProxy is None, "websockets is not installed")
    def test_a_url_websockets_refuses_is_worded_as_roomkit_s(self) -> None:
        assert InvalidProxy is not None and InvalidURI is not None and SecurityError is not None
        self.assert_worded_as_roomkit(
            [
                *(InvalidProxy(url, "scheme isn't supported") for url in MASKED_URLS),
                *(InvalidURI(url, "fragment identifier is meaningless") for url in MASKED_URLS),
                InvalidProxy(
                    proxy="http://user:secret@127.0.0.1:9/path", msg="path is meaningless"
                ),
                InvalidURI(uri="wss://user:secret#f", msg="fragment identifier is meaningless"),
                SecurityError("cannot follow redirect to non-secure URI ws://user:secret@h/x"),
                SecurityError("cannot follow redirect to non-secure URI ws://u:a@secret@h/x"),
            ]
        )

    # Each step of the rule, on the URLs and the refusals above, whatever
    # websockets and httpx2 the environment has: a URL with no host among
    # them, which websockets repeats whole. A refusal of a class the rule
    # copies that repeats no piece, and a failure of another class, are not
    # copied.
    def test_the_rule_is_roomkit_s(self) -> None:
        refusals = parsers_refusals()
        texts = [str(refused) for refused in refusals]
        texts += [f"{url} isn't a valid proxy: scheme isn't supported" for url in MASKED_URLS]
        steps: dict[str, list[Any]] = {
            "without_user_information": MASKED_URLS,
            "without_unread_user_information": MASKED_URLS,
            "without_urls_user_information": texts,
            "without_refused_url_pieces": texts,
            "masked_url_refusal": [*refusals, ValueError("boom"), OSError("boom")],
        }
        for step, given in steps.items():
            ours, theirs = getattr(_url_refusal, step), getattr(roomkit_url_refusal, step)
            for value in given:
                with self.subTest(step=step, value=value):
                    self.assertEqual(said(ours(value)), said(theirs(value)))

    # The copy's code is RoomKit's, name by name, docstrings left out: a
    # change of RoomKit's rule turns this red, whichever case it concerns.
    # `_url_refusals` is the one change, httpx2 looked up as httpx is: it is
    # compared on the classes it names.
    def test_the_copy_is_roomkit_s_code(self) -> None:
        theirs = definitions(roomkit_url_refusal)
        theirs["exception_text"] = definitions(roomkit_utils)["exception_text"]
        for name, code in definitions(_url_refusal).items():
            if name == "_url_refusals":
                continue
            with self.subTest(name=name):
                self.assertEqual(code, theirs.get(name), f"{name} is not RoomKit's")
        self.assertEqual(
            set(_url_refusal._url_refusals()), set(roomkit_url_refusal._url_refusals())
        )


class _Served:
    """A fake relay served by an event loop of its own, on a thread, which
    outlives the loops the test drives the source by."""

    def __init__(self) -> None:
        self.loop = asyncio.new_event_loop()
        self._thread = threading.Thread(target=self.loop.run_forever, daemon=True)
        self._thread.start()
        self.relay = LiveRelay()
        self.run(self.relay.__aenter__())

    def run(self, work: Any) -> Any:
        return asyncio.run_coroutine_threadsafe(work, self.loop).result(DEADLINE)

    def until(self, holds: Callable[[], bool]) -> None:
        self.run(asyncio.wait_for(self.relay.until(holds), DEADLINE))

    def close(self) -> None:
        self.run(self.relay.__aexit__(None, None, None))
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
    def setUp(self) -> None:
        self.served = _Served()
        self.addCleanup(self.served.close)

    # A source driven by one event loop, then by another, its start and its
    # stop taking turns in each: the second loop's stop waits its turn as
    # the first's did.
    def test_a_source_is_driven_by_one_loop_after_another(self) -> None:
        source = source_on(self.served.relay.url)

        async def contended() -> None:
            running = asyncio.create_task(source.start(nothing))
            # The start takes its turn, then awaits the native start.
            await asyncio.sleep(0)
            await source.stop()
            await asyncio.wait_for(running, DEADLINE)

        for _ in range(2):
            asyncio.run(contended())
        self.assertEqual(source.status, SourceStatus.STOPPED)

    # A start abandoned with its event loop, the loop closed while the
    # source is connected, and the source dropped: the collector ends the
    # source and its connection, as nothing holds them any more.
    def test_a_source_dropped_with_its_closed_loop_ends_its_connection(self) -> None:
        relay = self.served.relay
        source = source_on(relay.url)
        loop = asyncio.new_event_loop()

        async def connected(source: BuzzRelay) -> asyncio.Task[None]:
            running = asyncio.create_task(source.start(nothing))
            await asyncio.wait_for(asyncio.wrap_future(self._subscribed()), DEADLINE)
            return running

        running = loop.run_until_complete(connected(source))
        abandoned(loop)
        del running, source
        gc.collect()
        self.served.until(lambda: relay.ended(1))
        self.assertEqual(relay.connections[0]["ended"], "dropped")

    def _subscribed(self) -> Any:
        """A future of the served loop: done once the source subscribed."""
        relay = self.served.relay
        return asyncio.run_coroutine_threadsafe(
            relay.until(lambda: relay.subscribed(1)), self.served.loop
        )


def run(script: str) -> subprocess.CompletedProcess[str]:
    """`script` run in a new interpreter, after a send of the provider: the
    process's first call into the native module."""
    prelude = textwrap.dedent("""
        import asyncio, os, socket, warnings
        from roomkit.models.enums import ChannelType
        from roomkit.models.event import EventSource, RoomEvent, TextContent
        from roomkit.sources.base import SourceStatus
        from roomkit_providers.buzz import relay

        warnings.filterwarnings("ignore", category=DeprecationWarning)
        with socket.socket() as unused:
            unused.bind(("127.0.0.1", 0))
            port = unused.getsockname()[1]
        CHANNEL = "6f1c2b9e-4d3a-4f5b-8c7d-0e1f2a3b4c5d"
        KEY = "704a811c0ff7b229a1eff7c93f1ee8bc56df68bef79381b079d24f45b582d0f7"
        config = relay.BuzzConfig(relay_url=f"ws://127.0.0.1:{port}", private_key=KEY)
        source = relay.BuzzRelay(config, relay_channel_id=CHANNEL)
        provider = relay.Buzz(source)
        event_source = EventSource(channel_id="agent", channel_type=ChannelType.AI)
        event = RoomEvent(room_id="room-1", source=event_source, content=TextContent(body="Hi"))
        asyncio.run(provider.send(event, CHANNEL))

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
    # A child forked after its parent's first call starts no source, sends
    # nothing, builds no source and reads nothing of the native source,
    # each refused with RuntimeError: the source's status stays as it was,
    # its stop and the provider's close do nothing.
    def test_a_forked_child_starts_and_sends_nothing(self) -> None:
        result = run("""
            pid = os.fork()
            if pid == 0:
                refused = 0
                for call in (lambda: asyncio.run(source.start(emit)),
                             lambda: asyncio.run(provider.send(event, CHANNEL)),
                             lambda: relay.BuzzRelay(config, relay_channel_id=CHANNEL),
                             lambda: source._native.status,
                             lambda: source._native.error):
                    try:
                        call()
                    except RuntimeError:
                        refused += 1
                unchanged = source.status == SourceStatus.STOPPED
                stopped = asyncio.run(source.stop()) is None
                quiet = stopped and asyncio.run(provider.close()) is None
                os._exit(0 if refused == 5 and unchanged and quiet else 7)
            _, status = os.waitpid(pid, 0)
            print("child:", os.waitstatus_to_exitcode(status))
        """)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("child: 0", result.stdout)


if __name__ == "__main__":
    unittest.main()
