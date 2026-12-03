"""What every SMS provider shares, tested with none: the crossing of a send
(what it is handed, its measure, its result or its failure), of the secrets
and of what a class states of its own, of a signature check and of a
webhook's readers, and the timer of a split MMS, on the native module's
scripted SMS provider, which speaks no wire and belongs to no vendor.

The scripted provider is in the wheel built for the tests only (the
``testing`` feature): without it these tests are skipped.
"""

from __future__ import annotations

import asyncio
import inspect
import json
import subprocess
import sys
import textwrap
import time
import unittest
from datetime import UTC, datetime
from typing import Any

from pydantic import SecretStr
from roomkit.models.delivery import InboundMessage, ProviderResult
from roomkit.models.enums import ChannelType
from roomkit.models.event import EventSource, RoomEvent, TextContent
from roomkit.providers.ai import ProviderError
from roomkit.providers.sms import WebhookMeta
from roomkit_providers import _native
from roomkit_providers import sms as package
from roomkit_providers.sms._config import Config
from roomkit_providers.sms._provider import Provider, webhook_meta_reader, webhook_reader

if not hasattr(_native, "_scripted"):
    raise unittest.SkipTest("the scripted provider is in the wheel built for the tests only")


def scripted(**script: Any) -> Provider[Any]:
    native = _native.sms_provider("scripted", json.dumps(script), {}, "{}")
    return Provider._over(native)


class ScriptedSMSConfig(Config, vendor="scripted", rewritten=("name",)):
    """The scripted SMS provider's configuration, as a vendor states one:
    two secrets, and its name rewritten by the provider's own reading."""

    api_key: SecretStr
    webhook_secret: SecretStr | None = None
    from_number: str = "+15550001234"
    name: str | None = None


class ScriptedSMS(
    Provider[ScriptedSMSConfig],
    config=ScriptedSMSConfig,
    keys=("public_key=None",),
    verify=("url=None", "*", "tolerance_seconds=300"),
    mms="Scripted",
):
    """The scripted SMS provider, as a vendor states its class."""


class PlainSMS(Provider[ScriptedSMSConfig], config=ScriptedSMSConfig):
    """The scripted SMS provider, as a vendor that states nothing of its
    own states its class."""


def configured(**members: Any) -> ScriptedSMSConfig:
    return ScriptedSMSConfig(api_key="placeholder-not-a-key", **members)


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
    # The event, the recipient and the sender reach the provider as they
    # were handed; its result comes back as RoomKit's.
    async def test_what_the_send_is_handed_reaches_the_provider(self) -> None:
        provider = scripted(from_number="+15550009999")
        event = an_event()
        result = await provider.send(event, "+15145559999", from_="+15145550000")
        self.assertIsInstance(result, ProviderResult)
        self.assertTrue(result.success)
        self.assertEqual(result.provider_message_id, "scripted-1")
        handed = {"event": event.id, "to": "+15145559999", "from_": "+15145550000"}
        self.assertEqual({name: result.metadata[name] for name in handed}, handed)
        self.assertEqual(provider.name, "ScriptedSMSProvider")
        self.assertEqual(provider.from_number, "+15550009999")

    # A refusal is a result, not a failure.
    async def test_a_refusal_is_a_result(self) -> None:
        result = await scripted(refuses="auth_error").send(an_event(), "+15145559999")
        self.assertFalse(result.success)
        self.assertEqual(result.error, "auth_error")

    # The provider's measure is written on the telemetry its channel hands
    # it, under its name; a send that measured none writes none.
    async def test_the_measure_is_written_on_the_channel_s_telemetry(self) -> None:
        provider, measures = scripted(send_ms=12.5), Measures()
        provider._telemetry = measures
        await provider.send(an_event(), "+15145559999")
        written = ("roomkit.delivery.send_ms", 12.5, "ms", {"provider": "ScriptedSMSProvider"})
        self.assertEqual(measures.written, [written])
        unmeasured, measures = scripted(), Measures()
        unmeasured._telemetry = measures
        await unmeasured.send(an_event(), "+15145559999")
        self.assertEqual(measures.written, [])

    # A provider that measured its request and failed after it: the
    # measure is written, then its failure raised as RoomKit's.
    async def test_a_failure_after_the_measure_writes_it_first(self) -> None:
        provider, measures = scripted(send_ms=3.0, fails="the answer does not read"), Measures()
        provider._telemetry = measures
        with self.assertRaises(ProviderError) as raised:
            await provider.send(an_event(), "+15145559999")
        self.assertEqual(raised.exception.args[0], "the answer does not read")
        self.assertEqual(raised.exception.provider, "scripted")
        self.assertEqual([name for name, *_ in measures.written], ["roomkit.delivery.send_ms"])

    # A failure that is no provider's crosses in its words, as the
    # provider's; a panic is the provider's failure.
    async def test_a_failure_of_no_provider_or_a_panic_is_the_provider_s(self) -> None:
        with self.assertRaises(ProviderError) as raised:
            await scripted(fails_otherwise="no route").send(an_event(), "+15145559999")
        self.assertEqual(raised.exception.args[0], "no route")
        with self.assertRaises(ProviderError) as raised:
            await scripted(panics=True).send(an_event(), "+15145559999")
        self.assertEqual(raised.exception.args[0], "the provider stopped on an internal error")

    # A provider that does not name itself as its vendor states is not
    # built; an event that does not read is refused before anything is
    # sent; a configuration refused names no place in the package's text.
    async def test_what_cannot_be_read_is_refused(self) -> None:
        with self.assertRaises(Exception) as raised:
            _native.sms_provider("scripted", json.dumps({"name": "Another"}), {}, "{}")
        self.assertIn("does not name itself as its vendor states", str(raised.exception))
        native = _native.sms_provider("scripted", "{}", {}, "{}")
        with self.assertRaises(Exception) as raised:
            await native.send("{}", "+15145559999")
        self.assertIn("the request is refused", str(raised.exception))
        with self.assertRaises(ValueError) as raised:
            _native.sms_provider("scripted", json.dumps({"unknown": 1}), {}, "{}")
        self.assertIn("unknown field `unknown`", str(raised.exception))
        self.assertNotIn(" at line ", str(raised.exception))


class StatedTests(unittest.IsolatedAsyncioTestCase):
    # Every secret of the configuration crosses apart, opened by the native
    # module; what the class takes beside the configuration crosses by name.
    async def test_the_secrets_and_the_class_s_own_arguments_reach_the_provider(self) -> None:
        provider = ScriptedSMS(configured(webhook_secret="placeholder-secret"), public_key="pk")
        result = await provider.send(an_event(), "+15145559999")
        self.assertEqual(result.metadata["api_key"], "placeholder-not-a-key")
        self.assertEqual(result.metadata["webhook_secret"], "placeholder-secret")
        self.assertEqual(result.metadata["options"], {"public_key": "pk"})
        plain = await PlainSMS(configured()).send(an_event(), "+15145559999")
        self.assertEqual((plain.metadata["webhook_secret"], plain.metadata["options"]), (None, {}))

    # Each method takes exactly what the class states, as RoomKit's
    # provider of the vendor does; what a class does not join, it has not.
    def test_the_methods_take_what_the_class_states(self) -> None:
        self.assertEqual(str(inspect.signature(ScriptedSMS)), "(config, public_key=None)")
        self.assertEqual(
            str(inspect.signature(ScriptedSMS.verify_signature)),
            "(self, payload, signature, timestamp=None, url=None, *, tolerance_seconds=300)",
        )
        self.assertEqual(str(inspect.signature(PlainSMS)), "(config)")
        self.assertEqual(
            str(inspect.signature(PlainSMS.verify_signature)),
            "(self, payload, signature, timestamp=None)",
        )
        self.assertFalse(hasattr(PlainSMS, "parse_inbound"))
        self.assertFalse(hasattr(PlainSMS, "configure_mms"))
        with self.assertRaises(TypeError):
            ScriptedSMS(configured(), other=1)

    # The signature check is handed the payload, the signature and every
    # argument by name, defaults included; a call the signature refuses
    # raises Python's TypeError.
    def test_the_signature_check_is_handed_every_argument(self) -> None:
        provider = ScriptedSMS(configured(webhook_secret="s"))
        options = {"timestamp": "1", "url": "https://h/in", "tolerance_seconds": 300}
        signed = f"s|body|{json.dumps(options, separators=(',', ':'), sort_keys=True)}"
        self.assertTrue(provider.verify_signature(b"body", signed, "1", "https://h/in"))
        self.assertFalse(provider.verify_signature(b"body", signed, "1", url="https://other"))
        with self.assertRaises(TypeError):
            provider.verify_signature(b"body", signed, "1", "https://h/in", 5)

    # What the check refuses crosses as Python's own class.
    def test_a_refusal_of_the_check_crosses_as_python_s_class(self) -> None:
        for raises, raised in (
            ("value", ValueError),
            ("type", TypeError),
            ("not_implemented", NotImplementedError),
        ):
            with self.subTest(raises=raises):
                native = _native.sms_provider(
                    "scripted", json.dumps({"verify_raises": raises}), {}, "{}"
                )
                with self.assertRaises(raised) as caught:
                    PlainSMS._over(native).verify_signature(b"body", "signature")
                self.assertEqual(str(caught.exception), "the script refuses the signature")


read_scripted = webhook_reader("scripted", "*", "strict=True")
read_scripted_webhook_meta = webhook_meta_reader("scripted")


class ReaderTests(unittest.TestCase):
    # A webhook reader takes the payload, the channel and the keywords its
    # vendor states, and gives RoomKit's message.
    def test_a_webhook_reader_gives_roomkit_s_message(self) -> None:
        self.assertEqual(
            str(inspect.signature(read_scripted)), "(payload, channel_id, *, strict=True)"
        )
        message = read_scripted({"from": "+15145559999", "text": "Hi"}, "sms-main", strict=False)
        self.assertIsInstance(message, InboundMessage)
        self.assertEqual((message.sender_id, message.content.body), ("+15145559999", "Hi"))
        self.assertEqual(message.metadata, {"options": {"strict": False}})
        with self.assertRaises(TypeError):
            read_scripted({}, "sms-main", False)

    # What a reader refuses crosses as Python's own class.
    def test_a_refusal_of_a_reader_crosses_as_python_s_class(self) -> None:
        with self.assertRaises(ValueError):
            read_scripted({"raises": "value"}, "sms-main")
        with self.assertRaises(TypeError):
            read_scripted({"raises": "type"}, "sms-main")

    # A reader of a webhook's WebhookMeta gives RoomKit's, its time an
    # aware datetime.
    def test_a_webhook_meta_reader_gives_roomkit_s(self) -> None:
        payload = {"from": "+1", "to": "+2", "text": "Hi", "id": "m1", "at": "2026-01-28T14:00:00Z"}
        read = read_scripted_webhook_meta(payload)
        self.assertIsInstance(read, WebhookMeta)
        self.assertEqual((read.sender, read.recipient, read.body), ("+1", "+2", "Hi"))
        self.assertEqual(read.external_id, "m1")
        self.assertEqual(read.timestamp, datetime(2026, 1, 28, 14, tzinfo=UTC))
        self.assertEqual(read.raw, payload)

    # A vendor named in any case reads as RoomKit's function reads it; an
    # unknown one is refused with the vendors the package holds.
    def test_a_webhook_is_read_by_its_vendor_s_name(self) -> None:
        held = _native.sms_vendors
        try:
            _native.sms_vendors = lambda: ["scripted"]  # type: ignore[assignment]
            read = package.extract_sms_meta("SCRIPTED", {"from": "+1", "text": "Hi"})
            self.assertEqual(read.body, "Hi")
            with self.assertRaises(ValueError) as raised:
                package.extract_sms_meta("other", {})
            self.assertEqual(
                str(raised.exception), "Unknown SMS provider: other. Supported: scripted"
            )
        finally:
            _native.sms_vendors = held  # type: ignore[assignment]


FIRST = {"part": "first", "key": "k1", "from": "+15145559999", "text": "Look"}


class SplitMmsTests(unittest.IsolatedAsyncioTestCase):
    # A first part is kept, and once the configured time has passed its
    # text alone is handed to the callback, a function or a coroutine
    # function, on the loop that parsed it.
    async def test_a_first_part_is_handed_on_once_its_time_has_passed(self) -> None:
        for kind in ("function", "coroutine function"):
            with self.subTest(kind=kind):
                provider, handed = ScriptedSMS(configured()), []

                async def kept(message: InboundMessage, handed: list[Any] = handed) -> None:
                    handed.append(message)

                on_timeout = kept if kind == "coroutine function" else handed.append
                provider.configure_mms(timeout_seconds=0.01, on_timeout=on_timeout)
                self.assertIsNone(provider.parse_inbound(FIRST, "sms-main"))
                deadline = time.monotonic() + 5
                while not handed and time.monotonic() < deadline:  # noqa: ASYNC110
                    await asyncio.sleep(0.005)
                self.assertEqual([message.content.body for message in handed], ["Look"])

    # Any other webhook is its message; a part taken out before its time is
    # handed to no one.
    async def test_another_webhook_is_its_message(self) -> None:
        provider, handed = ScriptedSMS(configured()), []
        provider.configure_mms(timeout_seconds=0.01, on_timeout=handed.append)
        message = provider.parse_inbound({"from": "+1", "text": "Hi"}, "sms-main")
        self.assertIsInstance(message, InboundMessage)
        self.assertIsNone(provider.parse_inbound(FIRST, "sms-main"))
        self.assertIsNotNone(provider._native.take_timed_out("k1"))
        await asyncio.sleep(0.05)
        self.assertEqual(handed, [])

    # With no callback, the text is dropped and a warning logged, on the
    # logger of RoomKit's provider of the vendor the native provider names,
    # its words begun with the vendor's name the class states.
    async def test_with_no_callback_the_text_is_dropped_and_told(self) -> None:
        provider = ScriptedSMS(configured())
        provider.configure_mms(timeout_seconds=0.01)
        with self.assertLogs("roomkit.providers.scripted.sms", "WARNING") as logged:
            provider.parse_inbound(FIRST, "sms-main")
            await asyncio.sleep(0.05)
        said = (
            "Scripted MMS timeout: discarding orphaned text from +15145559999 "
            "(set on_timeout via configure_mms to handle this)"
        )
        self.assertEqual([record.getMessage() for record in logged.records], [said])


class NoLoopTests(unittest.TestCase):
    # Parsed with no event loop running, a first part starts no timer: it
    # waits for the rest however long it takes.
    def test_a_first_part_parsed_with_no_loop_starts_no_timer(self) -> None:
        provider, handed = ScriptedSMS(configured()), []
        provider.configure_mms(timeout_seconds=0.0, on_timeout=handed.append)
        self.assertIsNone(provider.parse_inbound(FIRST, "sms-main"))
        asyncio.run(asyncio.sleep(0.02))
        self.assertEqual(handed, [])
        self.assertIsNotNone(provider._native.take_timed_out("k1"))


class ConfigurationTests(unittest.TestCase):
    # An SMS vendor's configuration is read by the SMS entries, though a
    # vendor of another kind holds the same name.
    def test_each_kind_reads_its_own_configurations(self) -> None:
        form = json.loads(_native.sms_config_form("scripted", json.dumps({"send_ms": 1.5})))
        self.assertEqual(form["send_ms"], 1.5)
        with self.assertRaises(ValueError):
            _native.email_config_form("scripted", json.dumps({"from_number": "+1"}))
        config = configured(name="ScriptedSMSProvider")
        self.assertEqual(config.name, "ScriptedSMSProvider")
        self.assertNotIn("placeholder-not-a-key", repr(config))


class CancellationTests(unittest.IsolatedAsyncioTestCase):
    # Cancelling the task that awaits a send stops its work: nothing is
    # left running, and nothing is measured.
    async def test_a_cancelled_send_stops_its_work(self) -> None:
        provider, measures = scripted(hangs=True, send_ms=1.0), Measures()
        provider._telemetry = measures
        sending = asyncio.ensure_future(provider.send(an_event(), "+15145559999"))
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
        from roomkit_providers.sms._provider import Provider

        warnings.filterwarnings("ignore", category=DeprecationWarning)
        source = EventSource(channel_id="agent", channel_type=ChannelType.AI)
        event = RoomEvent(room_id="room-1", source=source, content=TextContent(body="Hello"))
        provider = Provider._over(_native.sms_provider("scripted", "{}", {}, "{}"))
        asyncio.run(provider.send(event, "+15145559999"))
    """)
    return subprocess.run(
        [sys.executable, "-X", "faulthandler", "-I", "-c", prelude + textwrap.dedent(script)],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )


class LifetimeTests(unittest.TestCase):
    # A child forked after its parent's first send builds no provider,
    # sends nothing and checks no signature; its close does nothing.
    def test_a_forked_child_builds_and_sends_nothing(self) -> None:
        result = run("""
            from pydantic import SecretStr
            from roomkit_providers.sms._config import Config

            class C(Config, vendor="scripted"):
                api_key: SecretStr | None = None

            class P(Provider[C], config=C):
                pass

            pid = os.fork()
            if pid == 0:
                refused = 0
                for call in (lambda: P(C()),
                             lambda: asyncio.run(provider.send(event, "+15145559999")),
                             lambda: provider.verify_signature(b"body", "signature")):
                    try:
                        call()
                    except RuntimeError:
                        refused += 1
                closed = asyncio.run(provider.close()) is None
                os._exit(0 if refused == 3 and closed else 7)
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
