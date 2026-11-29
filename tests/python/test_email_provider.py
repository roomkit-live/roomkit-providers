"""What every email provider shares, tested with none: the crossing of a
send (what it is handed, its measure, its result or its failure) on the
native module's scripted email provider, which speaks no wire and belongs
to no vendor.

The scripted provider is in the wheel built for the tests only (the
``testing`` feature): without it these tests are skipped.
"""

from __future__ import annotations

import asyncio
import json
import subprocess
import sys
import textwrap
import time
import unittest
from typing import Any

from roomkit.models.delivery import ProviderResult
from roomkit.models.enums import ChannelType
from roomkit.models.event import EventSource, RoomEvent, TextContent
from roomkit.providers.ai import ProviderError
from roomkit_providers import _native
from roomkit_providers.email._config import Config
from roomkit_providers.email._provider import Provider

if not hasattr(_native, "_scripted"):
    raise unittest.SkipTest("the scripted provider is in the wheel built for the tests only")


def scripted(**script: Any) -> Provider:
    return Provider._over(_native.email_provider("scripted", json.dumps(script), None))


class ScriptedEmailConfig(Config, vendor="scripted", rewritten=("name",)):
    """The scripted email provider's configuration, as a vendor states one:
    its name is rewritten by the provider's own reading."""

    name: str | None = None
    send_ms: float | None = None


class ScriptedEmail(Provider[ScriptedEmailConfig], config=ScriptedEmailConfig):
    """The scripted email provider, as a vendor states its class."""


def an_event() -> RoomEvent:
    source = EventSource(channel_id="agent", channel_type=ChannelType.AI)
    return RoomEvent(room_id="room-1", source=source, content=TextContent(body="Hello"))


class Measures:
    """The telemetry RoomKit's channel hands its provider."""

    def __init__(self) -> None:
        self.written: list[tuple[str, float, str, dict[str, Any]]] = []

    def record_metric(
        self, name: str, value: float, *, unit: str = "", attributes: Any = None
    ) -> None:
        self.written.append((name, value, unit, attributes or {}))


class CrossingTests(unittest.IsolatedAsyncioTestCase):
    # The event, the recipient, the sender and the subject reach the
    # provider as they were handed; its result comes back as RoomKit's.
    async def test_what_the_send_is_handed_reaches_the_provider(self) -> None:
        provider = scripted()
        event = an_event()
        result = await provider.send(event, "to@example.com", from_="me@example.com")
        self.assertIsInstance(result, ProviderResult)
        self.assertTrue(result.success)
        self.assertEqual(result.provider_message_id, "scripted-1")
        handed = {"event": event.id, "to": "to@example.com", "from_": "me@example.com"}
        self.assertEqual(result.metadata, {**handed, "subject": None})
        self.assertEqual(provider.name, "ScriptedEmailProvider")

    # A refusal is a result, not a failure.
    async def test_a_refusal_is_a_result(self) -> None:
        result = await scripted(refuses="auth_error").send(an_event(), "to@example.com")
        self.assertFalse(result.success)
        self.assertEqual(result.error, "auth_error")

    # The provider's measure is written on the telemetry its channel hands
    # it, under its name; a send that measured none writes none.
    async def test_the_measure_is_written_on_the_channel_s_telemetry(self) -> None:
        provider, measures = scripted(send_ms=12.5), Measures()
        provider._telemetry = measures
        await provider.send(an_event(), "to@example.com")
        written = ("roomkit.delivery.send_ms", 12.5, "ms", {"provider": "ScriptedEmailProvider"})
        self.assertEqual(measures.written, [written])
        unmeasured, measures = scripted(), Measures()
        unmeasured._telemetry = measures
        await unmeasured.send(an_event(), "to@example.com")
        self.assertEqual(measures.written, [])

    # A provider that measured its request and failed after it: the
    # measure is written, then its failure raised as RoomKit's, as
    # RoomKit's own providers do.
    async def test_a_failure_after_the_measure_writes_it_first(self) -> None:
        provider, measures = scripted(send_ms=3.0, fails="the answer does not read"), Measures()
        provider._telemetry = measures
        with self.assertRaises(ProviderError) as raised:
            await provider.send(an_event(), "to@example.com")
        self.assertEqual(raised.exception.args[0], "the answer does not read")
        self.assertEqual(raised.exception.provider, "scripted")
        self.assertEqual([name for name, *_ in measures.written], ["roomkit.delivery.send_ms"])

    # A failure that is no provider's crosses in its words, as the
    # provider's.
    async def test_a_failure_of_no_provider_crosses_in_its_words(self) -> None:
        with self.assertRaises(ProviderError) as raised:
            await scripted(fails_otherwise="no route").send(an_event(), "to@example.com")
        self.assertEqual(raised.exception.args[0], "no route")
        self.assertEqual(raised.exception.provider, "scripted")

    # A panic of the send is the provider's failure.
    async def test_a_panic_is_the_provider_s_failure(self) -> None:
        with self.assertRaises(ProviderError) as raised:
            await scripted(panics=True).send(an_event(), "to@example.com")
        self.assertEqual(raised.exception.args[0], "the provider stopped on an internal error")

    # A provider that does not name itself as its vendor states is not
    # built.
    def test_a_misnamed_provider_is_refused(self) -> None:
        with self.assertRaises(Exception) as raised:
            _native.email_provider("scripted", json.dumps({"name": "AnotherProvider"}), None)
        self.assertIn("does not name itself as its vendor states", str(raised.exception))

    # An event that does not read is refused before anything is sent.
    async def test_an_event_that_does_not_read_is_refused(self) -> None:
        native = _native.email_provider("scripted", "{}", None)
        with self.assertRaises(Exception) as raised:
            await native.send("{}", "to@example.com")
        self.assertIn("the request is refused", str(raised.exception))

    # A configuration refused is refused in its reader's words alone, which
    # name no place in the JSON text the package wrote.
    def test_a_configuration_refused_names_no_place_in_its_text(self) -> None:
        with self.assertRaises(ValueError) as raised:
            _native.email_provider("scripted", json.dumps({"unknown": 1}), None)
        self.assertIn("unknown field `unknown`", str(raised.exception))
        self.assertNotIn(" at line ", str(raised.exception))


class ConfigurationTests(unittest.TestCase):
    # An email vendor's configuration is read by the email entries, though
    # a language model's vendor holds the same name.
    def test_each_kind_reads_its_own_configurations(self) -> None:
        email = json.loads(_native.email_config_form("scripted", json.dumps({"send_ms": 1.5})))
        self.assertEqual(email["send_ms"], 1.5)
        with self.assertRaises(ValueError):
            _native.config_form("scripted", json.dumps({"send_ms": 1.5}))
        config = ScriptedEmailConfig(name="ScriptedEmailProvider", send_ms=2.0)
        self.assertEqual(config.name, "ScriptedEmailProvider")
        self.assertEqual(ScriptedEmail(config).name, "ScriptedEmailProvider")


class CancellationTests(unittest.IsolatedAsyncioTestCase):
    # Cancelling the task that awaits a send stops its work: nothing is
    # left running, and nothing is measured.
    async def test_a_cancelled_send_stops_its_work(self) -> None:
        provider, measures = scripted(hangs=True, send_ms=1.0), Measures()
        provider._telemetry = measures
        sending = asyncio.ensure_future(provider.send(an_event(), "to@example.com"))
        deadline = time.monotonic() + 5
        # The native work has no event to await: it is polled, to a deadline.
        while not _native._activity() and time.monotonic() < deadline:  # noqa: ASYNC110
            await asyncio.sleep(0.005)
        self.assertGreater(_native._activity(), 0)
        sending.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await sending
        while _native._activity() and time.monotonic() < deadline:  # noqa: ASYNC110
            await asyncio.sleep(0.005)
        self.assertEqual(_native._activity(), 0)
        self.assertEqual(measures.written, [])


def run(script: str) -> subprocess.CompletedProcess[str]:
    """`script` run in a new interpreter, which first sends once."""
    prelude = textwrap.dedent("""
        import asyncio, os, warnings
        from roomkit.models.enums import ChannelType
        from roomkit.models.event import EventSource, RoomEvent, TextContent
        from roomkit_providers import _native
        from roomkit_providers.email._provider import Provider

        warnings.filterwarnings("ignore", category=DeprecationWarning)
        source = EventSource(channel_id="agent", channel_type=ChannelType.AI)
        event = RoomEvent(room_id="room-1", source=source, content=TextContent(body="Hello"))
        provider = Provider._over(_native.email_provider("scripted", "{}", None))
        asyncio.run(provider.send(event, "to@example.com"))
    """)
    return subprocess.run(
        [sys.executable, "-X", "faulthandler", "-I", "-c", prelude + textwrap.dedent(script)],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )


class LifetimeTests(unittest.TestCase):
    # A child forked after its parent's first send builds no provider and
    # sends nothing, as one of any other kind; its close does nothing.
    def test_a_forked_child_builds_and_sends_nothing(self) -> None:
        result = run("""
            from roomkit_providers.email._config import Config

            class C(Config, vendor="scripted"):
                name: str | None = None

            class P(Provider[C], config=C):
                pass

            pid = os.fork()
            if pid == 0:
                refused = 0
                for call in (lambda: P(C()),
                             lambda: asyncio.run(provider.send(event, "to@example.com"))):
                    try:
                        call()
                    except RuntimeError:
                        refused += 1
                closed = asyncio.run(provider.close()) is None
                os._exit(0 if refused == 2 and closed else 7)
            _, status = os.waitpid(pid, 0)
            print("child:", os.waitstatus_to_exitcode(status))
        """)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("child: 0", result.stdout)

    # Once the interpreter is exiting, a close does nothing and raises
    # nothing, as a provider of any other kind.
    def test_a_close_while_exiting_raises_nothing(self) -> None:
        result = run("""
            _native._shutdown()
            print("closed:", asyncio.run(provider.close()))
        """)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("closed: None", result.stdout)


if __name__ == "__main__":
    unittest.main()
