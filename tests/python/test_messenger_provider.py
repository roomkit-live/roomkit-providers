"""What every Messenger provider shares, tested with none: the crossing of
a send (what it is handed, its measure, its result or its failure), of the
secrets, of a signature check and of a webhook's reader, on the native
module's scripted Messenger provider, which speaks no wire and belongs to
no vendor.

The scripted provider is in the wheel built for the tests only (the
``testing`` feature): without it these tests are skipped.
"""

from __future__ import annotations

import inspect
import json
import unittest
from typing import Any

from pydantic import SecretStr
from roomkit.models.delivery import InboundMessage, ProviderResult
from roomkit.models.enums import ChannelType
from roomkit.models.event import EventSource, RoomEvent, TextContent
from roomkit.providers.ai import ProviderError
from roomkit_providers import _native
from roomkit_providers.messenger._config import Config
from roomkit_providers.messenger._provider import Provider, webhook_reader

if not hasattr(_native, "_scripted"):
    raise unittest.SkipTest("the scripted provider is in the wheel built for the tests only")


def scripted(**script: Any) -> Provider[Any]:
    native = _native.messenger_provider("scripted", json.dumps(script), {})
    return Provider._over(native)


class ScriptedMessengerConfig(
    Config, vendor="scripted", rewritten=("name",), key="page_access_token"
):
    """The scripted Messenger provider's configuration, as a vendor states
    one: two secrets, and its name rewritten by the provider's own
    reading."""

    page_access_token: SecretStr
    app_secret: SecretStr | None = None
    name: str | None = None


class ScriptedMessenger(Provider[ScriptedMessengerConfig], config=ScriptedMessengerConfig):
    """The scripted Messenger provider, as a vendor states its class."""


def configured(**members: Any) -> ScriptedMessengerConfig:
    return ScriptedMessengerConfig(page_access_token="placeholder-not-a-key", **members)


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
    # The event and the recipient reach the provider as they were handed,
    # the secrets apart; its result comes back as RoomKit's.
    async def test_what_the_send_is_handed_reaches_the_provider(self) -> None:
        provider = ScriptedMessenger(configured(app_secret="placeholder-secret"))
        event = an_event()
        result = await provider.send(event, "psid-1")
        self.assertIsInstance(result, ProviderResult)
        self.assertEqual(result.provider_message_id, "scripted-1")
        handed = {
            "event": event.id,
            "to": "psid-1",
            "page_access_token": "placeholder-not-a-key",
            "app_secret": "placeholder-secret",
        }
        self.assertEqual({name: result.metadata[name] for name in handed}, handed)
        self.assertEqual(provider.name, "ScriptedMessengerProvider")
        self.assertEqual(list(inspect.signature(ScriptedMessenger).parameters), ["config"])

    # A refusal is a result; the measure is written, then a failure raised
    # as RoomKit's.
    async def test_a_refusal_is_a_result_and_a_failure_is_roomkit_s(self) -> None:
        refused = await scripted(refuses="graph_190").send(an_event(), "psid-1")
        self.assertEqual((refused.success, refused.error), (False, "graph_190"))
        provider, measures = scripted(send_ms=3.0, fails="the answer does not read"), Measures()
        provider._telemetry = measures
        with self.assertRaises(ProviderError) as raised:
            await provider.send(an_event(), "psid-1")
        self.assertEqual(raised.exception.args[0], "the answer does not read")
        written = ("roomkit.delivery.send_ms", 3.0, "ms", {"provider": "ScriptedMessengerProvider"})
        self.assertEqual(measures.written, [written])

    # A provider that does not name itself as its vendor states is not
    # built.
    def test_a_provider_misnamed_is_refused(self) -> None:
        with self.assertRaises(Exception) as raised:
            _native.messenger_provider("scripted", json.dumps({"name": "Another"}), {})
        self.assertIn("does not name itself as its vendor states", str(raised.exception))


class SignatureTests(unittest.TestCase):
    # The check is handed the payload and the signature; what it refuses
    # crosses as Python's own class.
    def test_the_check_is_handed_both_and_refuses_as_python(self) -> None:
        provider = ScriptedMessenger(configured(app_secret="s"))
        self.assertTrue(provider.verify_signature(b"body", "s|body"))
        self.assertFalse(provider.verify_signature(b"body", "s|other"))
        with self.assertRaises(ValueError):
            ScriptedMessenger(configured()).verify_signature(b"body", "s|body")
        parameters = inspect.signature(ScriptedMessenger.verify_signature).parameters
        self.assertEqual(list(parameters), ["self", "payload", "signature"])


read_scripted = webhook_reader("scripted")


class ReaderTests(unittest.TestCase):
    # A webhook reader gives the list of RoomKit's messages a webhook brings.
    def test_a_webhook_reader_gives_roomkit_s_messages(self) -> None:
        payload = {"messages": [{"from": "u1", "text": "Hi"}, {"from": "u2", "text": "Yo"}]}
        read = read_scripted(payload, "messenger-main")
        self.assertTrue(all(isinstance(message, InboundMessage) for message in read))
        self.assertEqual(
            [(message.sender_id, message.content.body) for message in read],
            [("u1", "Hi"), ("u2", "Yo")],
        )
        self.assertEqual(read_scripted({}, "messenger-main"), [])
        with self.assertRaises(ValueError):
            read_scripted({"raises": "value"}, "messenger-main")


class ConfigurationTests(unittest.TestCase):
    # A Messenger vendor's configuration is read by the Messenger entries,
    # though a vendor of another kind holds the same name.
    def test_each_kind_reads_its_own_configurations(self) -> None:
        form = json.loads(_native.messenger_config_form("scripted", json.dumps({"send_ms": 1.5})))
        self.assertEqual(form["send_ms"], 1.5)
        with self.assertRaises(ValueError):
            _native.rcs_config_form("scripted", json.dumps({"page_access_token": "x"}))
        self.assertNotIn("placeholder-not-a-key", repr(configured()))
        # The vendors the module holds, the scripted one never among them.
        self.assertNotIn("scripted", _native.messenger_vendors())
        self.assertTrue(_native.messenger_vendors())


if __name__ == "__main__":
    unittest.main()
