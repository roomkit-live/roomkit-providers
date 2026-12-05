"""What every Telegram provider shares, tested with none: the crossing of
a send (what it is handed, its measure, its result or its failure), of the
secrets, of a signature check and of a webhook's reader, on the native
module's scripted Telegram provider, which speaks no wire and belongs to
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
from roomkit import TelegramChannel
from roomkit.models.delivery import InboundMessage, ProviderResult
from roomkit.models.enums import ChannelType
from roomkit.models.event import EventSource, RoomEvent, TextContent
from roomkit.providers.ai import ProviderError
from roomkit_providers import _native
from roomkit_providers.telegram._config import Config
from roomkit_providers.telegram._provider import (
    Api,
    Provider,
    callback_reader,
    entity_reader,
    mention_reader,
    message_reader,
    read,
    update_reader,
    webhook_reader,
)

if not hasattr(_native, "_scripted"):
    raise unittest.SkipTest("the scripted provider is in the wheel built for the tests only")


def scripted(**script: Any) -> Provider[Any]:
    native = _native.telegram_provider("scripted", json.dumps(script), {})
    return Provider._over(native)


class ScriptedTelegramConfig(Config, vendor="scripted", rewritten=("name",), key="bot_token"):
    """The scripted Telegram provider's configuration, as a vendor states
    one: two secrets, and its name rewritten by the provider's own
    reading."""

    bot_token: SecretStr
    webhook_secret: SecretStr | None = None
    name: str | None = None


class ScriptedTelegram(Provider[ScriptedTelegramConfig], config=ScriptedTelegramConfig):
    """The scripted Telegram provider, as a vendor states its class."""


def configured(**members: Any) -> ScriptedTelegramConfig:
    return ScriptedTelegramConfig(bot_token="placeholder-not-a-key", **members)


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
        provider = ScriptedTelegram(configured(webhook_secret="placeholder-secret"))
        event = an_event()
        result = await provider.send(event, "-100777")
        self.assertIsInstance(result, ProviderResult)
        self.assertEqual(result.provider_message_id, "scripted-1")
        handed = {
            "event": event.id,
            "to": "-100777",
            "bot_token": "placeholder-not-a-key",
            "webhook_secret": "placeholder-secret",
        }
        self.assertEqual({name: result.metadata[name] for name in handed}, handed)
        self.assertEqual(provider.name, "ScriptedTelegramProvider")
        self.assertEqual(list(inspect.signature(ScriptedTelegram).parameters), ["config"])

    # A refusal is a result; the measure is written, then a failure raised
    # as RoomKit's.
    async def test_a_refusal_is_a_result_and_a_failure_is_roomkit_s(self) -> None:
        refused = await scripted(refuses="telegram_403").send(an_event(), "-100777")
        self.assertEqual((refused.success, refused.error), (False, "telegram_403"))
        provider, measures = scripted(send_ms=3.0, fails="the answer does not read"), Measures()
        provider._telemetry = measures
        with self.assertRaises(ProviderError) as raised:
            await provider.send(an_event(), "-100777")
        self.assertEqual(raised.exception.args[0], "the answer does not read")
        written = ("roomkit.delivery.send_ms", 3.0, "ms", {"provider": "ScriptedTelegramProvider"})
        self.assertEqual(measures.written, [written])

    # Whether the provider changes a message by Telegram's ids is the native
    # provider's word, whatever the vendor: RoomKit's channel then declares
    # edits and deletes on it (RFC §6.6).
    def test_a_change_by_the_platform_s_ids_is_the_native_provider_s_word(self) -> None:
        for said in (False, True):
            provider = scripted(changes_by_provider_message_id=said)
            self.assertIs(provider.changes_by_provider_message_id, said)
            declared = TelegramChannel("tg", provider=provider).capabilities()
            self.assertEqual(
                (declared.supports_edit, declared.changes_by_provider_message_id), (said, said)
            )

    # A provider that does not name itself as its vendor states is not
    # built.
    def test_a_provider_misnamed_is_refused(self) -> None:
        with self.assertRaises(Exception) as raised:
            _native.telegram_provider("scripted", json.dumps({"name": "Another"}), {})
        self.assertIn("does not name itself as its vendor states", str(raised.exception))


class SignatureTests(unittest.TestCase):
    # The check is handed the payload and the signature; what it refuses
    # crosses as Python's own class.
    def test_the_check_is_handed_both_and_refuses_as_python(self) -> None:
        provider = ScriptedTelegram(configured(webhook_secret="s"))
        self.assertTrue(provider.verify_signature(b"body", "s|body"))
        self.assertFalse(provider.verify_signature(b"body", "s|other"))
        with self.assertRaises(ValueError):
            ScriptedTelegram(configured()).verify_signature(b"body", "s|body")
        parameters = inspect.signature(ScriptedTelegram.verify_signature).parameters
        self.assertEqual(list(parameters), ["self", "payload", "signature"])


read_scripted = webhook_reader("scripted")


class ReaderTests(unittest.TestCase):
    # A webhook reader gives the list of RoomKit's messages a webhook brings.
    def test_a_webhook_reader_gives_roomkit_s_messages(self) -> None:
        payload = {"messages": [{"from": "u1", "text": "Hi"}, {"from": "u2", "text": "Yo"}]}
        read = read_scripted(payload, "telegram-main")
        self.assertTrue(all(isinstance(message, InboundMessage) for message in read))
        self.assertEqual(
            [(message.sender_id, message.content.body) for message in read],
            [("u1", "Hi"), ("u2", "Yo")],
        )
        self.assertEqual(read_scripted({}, "telegram-main"), [])
        with self.assertRaises(ValueError):
            read_scripted({"raises": "value"}, "telegram-main")


class ScriptedApi(Api, config=ScriptedTelegramConfig):
    """The scripted provider's methods alone, as a vendor states its class."""


class MethodTests(unittest.IsolatedAsyncioTestCase):
    # Each method of the platform's API crosses with its keywords and comes
    # back as RoomKit's result; a failure is RoomKit's; a download is bytes.
    async def test_each_method_crosses_with_its_keywords(self) -> None:
        provider = ScriptedTelegram(configured())
        answer = await provider._api("get_updates", limit=5, offset=None)
        self.assertEqual(
            answer, {"method": "get_updates", "arguments": {"limit": 5, "offset": None}}
        )
        # A failure that is no provider's own carries the provider's label.
        with self.assertRaises(ProviderError) as raised:
            await provider._api("raises")
        self.assertEqual(raised.exception.provider, "scripted")
        self.assertEqual(await provider.download_file("voice/1.oga"), b"voice/1.oga")
        self.assertIsNone(await provider.download_file("missing"))
        parameters = inspect.signature(ScriptedTelegram.set_webhook).parameters
        self.assertEqual(
            list(parameters), ["self", "url", "secret", "allowed_updates", "drop_pending_updates"]
        )

    # The API alone is no RoomKit provider, and is built as the provider is.
    async def test_the_api_alone_has_no_send(self) -> None:
        api = ScriptedApi(configured())
        self.assertFalse(hasattr(api, "send") or hasattr(api, "name"))
        self.assertEqual((await api._api("get_me"))["method"], "get_me")
        await api.close()


class OtherReaderTests(unittest.TestCase):
    # Each reader's keywords cross, its answer back; a refusal crosses as
    # Python's own class.
    def test_each_reader_crosses_with_its_keywords(self) -> None:
        self.assertEqual(
            read("scripted", "entity_text", text="a", entity={}),
            {"function": "entity_text", "arguments": {"text": "a", "entity": {}}},
        )
        with self.assertRaises(TypeError):
            read("scripted", "raises")
        parameters = inspect.signature(mention_reader("scripted")).parameters
        self.assertEqual(list(parameters), ["msg", "bot_username", "bot_id"])
        for maker in (message_reader, update_reader, callback_reader, entity_reader):
            self.assertTrue(callable(maker("scripted")))


class ConfigurationTests(unittest.TestCase):
    # A Telegram vendor's configuration is read by the Telegram entries,
    # though a vendor of another kind holds the same name.
    def test_each_kind_reads_its_own_configurations(self) -> None:
        form = json.loads(_native.telegram_config_form("scripted", json.dumps({"send_ms": 1.5})))
        self.assertEqual(form["send_ms"], 1.5)
        with self.assertRaises(ValueError):
            _native.messenger_config_form("scripted", json.dumps({"bot_token": 7}))
        self.assertNotIn("placeholder-not-a-key", repr(configured()))
        # The vendors the module holds, the scripted one never among them.
        self.assertNotIn("scripted", _native.telegram_vendors())
        self.assertTrue(_native.telegram_vendors())


if __name__ == "__main__":
    unittest.main()
