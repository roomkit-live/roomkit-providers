"""What every RCS provider shares, tested with none: the crossing of a send
(what it is handed, the fallback setting read as RoomKit's providers read
it, its measure, its result or its failure), of a check of a number's
capability, of the secrets and of what a class states of its own, of a
signature check and of a webhook's reader, on the native module's scripted
RCS provider, which speaks no wire and belongs to no vendor.

The scripted provider is in the wheel built for the tests only (the
``testing`` feature): without it these tests are skipped.
"""

from __future__ import annotations

import asyncio
import inspect
import json
import time
import unittest
from typing import Any

from pydantic import SecretStr
from roomkit.models.delivery import InboundMessage
from roomkit.models.enums import ChannelType
from roomkit.models.event import EventSource, RoomEvent, TextContent
from roomkit.providers.ai import ProviderError
from roomkit.providers.rcs import RCSDeliveryResult
from roomkit_providers import _native
from roomkit_providers.rcs._config import Config
from roomkit_providers.rcs._provider import Provider, webhook_reader

if not hasattr(_native, "_scripted"):
    raise unittest.SkipTest("the scripted provider is in the wheel built for the tests only")


def scripted(**script: Any) -> Provider[Any]:
    native = _native.rcs_provider("scripted", json.dumps(script), {}, "{}")
    return Provider._over(native)


class ScriptedRCSConfig(Config, vendor="scripted", rewritten=("name",)):
    """The scripted RCS provider's configuration, as a vendor states one:
    two secrets, and its name rewritten by the provider's own reading."""

    api_key: SecretStr
    webhook_secret: SecretStr | None = None
    sender_id: str = "agent"
    name: str | None = None


class ScriptedRCS(
    Provider[ScriptedRCSConfig],
    config=ScriptedRCSConfig,
    keys=("public_key=None",),
    verify=("url=None", "*", "tolerance_seconds=300"),
):
    """The scripted RCS provider, as a vendor states its class."""


class PlainRCS(Provider[ScriptedRCSConfig], config=ScriptedRCSConfig):
    """The scripted RCS provider, as a vendor that states nothing of its
    own states its class."""


def configured(**members: Any) -> ScriptedRCSConfig:
    return ScriptedRCSConfig(api_key="placeholder-not-a-key", **members)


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
    # The event, the recipient and the fallback setting reach the provider
    # as they were handed; its result comes back as RoomKit's, the channel
    # that carried the message and the fallback among it.
    async def test_what_the_send_is_handed_reaches_the_provider(self) -> None:
        provider = scripted(sender_id="agent-1", falls_back=True)
        event = an_event()
        result = await provider.send(event, "+15145559999")
        self.assertIsInstance(result, RCSDeliveryResult)
        self.assertEqual(result.provider_message_id, "scripted-1")
        self.assertEqual((result.channel_used, result.fallback), ("sms", True))
        handed = {"event": event.id, "to": "+15145559999", "fallback": True}
        self.assertEqual({name: result.metadata[name] for name in handed}, handed)
        kept = await provider.send(event, "+15145559999", fallback=False)
        self.assertEqual((kept.channel_used, kept.fallback), ("rcs", False))
        self.assertEqual(provider.name, "ScriptedRCSProvider")
        self.assertEqual(provider.sender_id, "agent-1")
        self.assertTrue(provider.supports_fallback)
        self.assertFalse(scripted(supports_fallback=False).supports_fallback)

    # The fallback setting is read as RoomKit's providers read it, `if
    # fallback:`: None, zero and an empty text allow none.
    async def test_the_fallback_is_read_as_python_s_truth(self) -> None:
        provider = scripted()
        read = []
        for fallback in (True, False, None, 0, "", "yes", 1):
            result = await provider.send(an_event(), "+1", fallback=fallback)
            read.append(result.metadata["fallback"])
        self.assertEqual(read, [True, False, False, False, False, True, True])
        with self.assertRaises(TypeError):
            await provider.send(an_event(), "+1", False)  # type: ignore[misc]

    # A refusal is a result, not a failure.
    async def test_a_refusal_is_a_result(self) -> None:
        result = await scripted(refuses="auth_error").send(an_event(), "+15145559999")
        self.assertFalse(result.success)
        self.assertEqual((result.error, result.channel_used), ("auth_error", "rcs"))

    # The provider's measure is written on the telemetry its channel hands
    # it, under its name; a failure after it writes it first.
    async def test_the_measure_is_written_then_a_failure_raised(self) -> None:
        provider, measures = scripted(send_ms=12.5), Measures()
        provider._telemetry = measures
        await provider.send(an_event(), "+15145559999")
        written = ("roomkit.delivery.send_ms", 12.5, "ms", {"provider": "ScriptedRCSProvider"})
        self.assertEqual(measures.written, [written])
        failing, measures = scripted(send_ms=3.0, fails="the answer does not read"), Measures()
        failing._telemetry = measures
        with self.assertRaises(ProviderError) as raised:
            await failing.send(an_event(), "+15145559999")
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
    # sent.
    async def test_what_cannot_be_read_is_refused(self) -> None:
        with self.assertRaises(Exception) as raised:
            _native.rcs_provider("scripted", json.dumps({"name": "Another"}), {}, "{}")
        self.assertIn("does not name itself as its vendor states", str(raised.exception))
        native = _native.rcs_provider("scripted", "{}", {}, "{}")
        with self.assertRaises(Exception) as raised:
            await native.send("{}", "+15145559999")
        self.assertIn("the request is refused", str(raised.exception))


class CapabilityTests(unittest.IsolatedAsyncioTestCase):
    # A check of a number answers as the provider does.
    async def test_a_check_answers_as_the_provider(self) -> None:
        self.assertTrue(await scripted(capable=True).check_capability("+15145559999"))
        self.assertFalse(await scripted().check_capability("+15145559999"))

    # What a check raises crosses as RoomKit's provider of the vendor
    # raises it: Python's own class, or RoomKit's ProviderError.
    async def test_a_refusal_of_a_check_crosses_as_python_s_class(self) -> None:
        for raises, raised in (
            ("not_implemented", NotImplementedError),
            ("value", ValueError),
            ("provider", ProviderError),
        ):
            with self.subTest(raises=raises):
                provider = scripted(capability_raises=raises)
                with self.assertRaises(raised) as caught:
                    await provider.check_capability("+15145559999")
                self.assertIn("the script refuses +15145559999", str(caught.exception))


class StatedTests(unittest.IsolatedAsyncioTestCase):
    # Every secret of the configuration crosses apart, opened by the native
    # module; what the class takes beside the configuration crosses by name.
    async def test_the_secrets_and_the_class_s_own_arguments_reach_the_provider(self) -> None:
        provider = ScriptedRCS(configured(webhook_secret="placeholder-secret"), public_key="pk")
        result = await provider.send(an_event(), "+15145559999")
        self.assertEqual(result.metadata["api_key"], "placeholder-not-a-key")
        self.assertEqual(result.metadata["webhook_secret"], "placeholder-secret")
        self.assertEqual(result.metadata["options"], {"public_key": "pk"})
        plain = await PlainRCS(configured()).send(an_event(), "+15145559999")
        self.assertEqual((plain.metadata["webhook_secret"], plain.metadata["options"]), (None, {}))

    # Each method takes exactly what the class states, as RoomKit's
    # provider of the vendor does.
    def test_the_methods_take_what_the_class_states(self) -> None:
        self.assertEqual(str(inspect.signature(ScriptedRCS)), "(config, public_key=None)")
        self.assertEqual(
            str(inspect.signature(ScriptedRCS.verify_signature)),
            "(self, payload, signature, timestamp=None, url=None, *, tolerance_seconds=300)",
        )
        self.assertEqual(str(inspect.signature(PlainRCS)), "(config)")
        self.assertEqual(
            str(inspect.signature(PlainRCS.verify_signature)),
            "(self, payload, signature, timestamp=None)",
        )
        with self.assertRaises(TypeError):
            ScriptedRCS(configured(), other=1)

    # The signature check is handed the payload, the signature and every
    # argument by name, defaults included.
    def test_the_signature_check_is_handed_every_argument(self) -> None:
        provider = ScriptedRCS(configured(webhook_secret="s"))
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
                native = _native.rcs_provider(
                    "scripted", json.dumps({"verify_raises": raises}), {}, "{}"
                )
                with self.assertRaises(raised) as caught:
                    PlainRCS._over(native).verify_signature(b"body", "signature")
                self.assertEqual(str(caught.exception), "the script refuses the signature")

    # The provider reads no webhook of its own: RoomKit's base class's
    # parse_webhook raises NotImplementedError.
    async def test_the_provider_reads_no_webhook(self) -> None:
        with self.assertRaises(NotImplementedError):
            await scripted().parse_webhook({})


read_scripted = webhook_reader("scripted", "*", "strict=True")


class ReaderTests(unittest.TestCase):
    # A webhook reader takes the payload, the channel and the keywords its
    # vendor states, and gives RoomKit's message.
    def test_a_webhook_reader_gives_roomkit_s_message(self) -> None:
        self.assertEqual(
            str(inspect.signature(read_scripted)), "(payload, channel_id, *, strict=True)"
        )
        message = read_scripted({"from": "+15145559999", "text": "Hi"}, "rcs-main", strict=False)
        self.assertIsInstance(message, InboundMessage)
        self.assertEqual((message.sender_id, message.content.body), ("+15145559999", "Hi"))
        self.assertEqual(message.metadata, {"options": {"strict": False}})
        with self.assertRaises(TypeError):
            read_scripted({}, "rcs-main", False)

    # What a reader refuses crosses as Python's own class.
    def test_a_refusal_of_a_reader_crosses_as_python_s_class(self) -> None:
        with self.assertRaises(ValueError):
            read_scripted({"raises": "value"}, "rcs-main")
        with self.assertRaises(TypeError):
            read_scripted({"raises": "type"}, "rcs-main")


class ConfigurationTests(unittest.TestCase):
    # An RCS vendor's configuration is read by the RCS entries, though a
    # vendor of another kind holds the same name.
    def test_each_kind_reads_its_own_configurations(self) -> None:
        form = json.loads(_native.rcs_config_form("scripted", json.dumps({"send_ms": 1.5})))
        self.assertEqual(form["send_ms"], 1.5)
        with self.assertRaises(ValueError):
            _native.sms_config_form("scripted", json.dumps({"capable": True}))
        config = configured(name="ScriptedRCSProvider")
        self.assertEqual(config.name, "ScriptedRCSProvider")
        self.assertNotIn("placeholder-not-a-key", repr(config))
        # The vendors the module holds, the scripted one never among them.
        self.assertNotIn("scripted", _native.rcs_vendors())
        self.assertTrue(_native.rcs_vendors())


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


if __name__ == "__main__":
    unittest.main()
