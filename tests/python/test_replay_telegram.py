"""The recorded Telegram cases replayed through the package's Telegram
provider.

Each case of ``python_telegram_cases.json``, captured on RoomKit's own
``TelegramBotProvider``, is asked of the package's provider as RoomKit's
``TelegramChannel`` (a send) or a host (a Bot API method) asks it, against
a local fake of the Bot API: the requests sent, the result or the error
given and the measures written are Python's, as the Rust replay finds them.
Each case of ``python_telegram_signature_cases.json`` is asked of its
``verify_signature``, each of ``python_telegram_inbound_cases.json`` of
``parse_telegram_webhook``, and each of ``python_telegram_reader_cases.json``
of its reader: the same decision, the same messages, the same answer.
Every case given otherwise is named, with the start of each difference, as
the Rust replay names it.
"""

from __future__ import annotations

import unittest

from roomkit.providers.telegram import TelegramConfig as RoomKitTelegramConfig
from roomkit_providers.telegram import botapi
from sms_replay import every_case
from telegram_replay import TelegramReplays, every_reader, every_send, received, verified

BOT = TelegramReplays(
    vendor="botapi",
    provider=botapi.TelegramBot,
    config=botapi.TelegramConfig,
    module=botapi,
)


class EveryCallReplaysAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_bot(self) -> None:
        counts, wrong = await every_send(BOT)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 143})


class EverySignatureWebhookAndReaderIsAsPython(unittest.TestCase):
    def test_signatures(self) -> None:
        counts, wrong = every_case(BOT, "signature", verified, BOT.signatures)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 9})

    def test_webhooks(self) -> None:
        counts, wrong = every_case(BOT, "inbound", received, BOT.webhooks)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 35})

    def test_readers(self) -> None:
        self.assertEqual(every_reader(BOT), [])


class TelegramAuditTests(unittest.TestCase):
    def test_readers_preserve_the_original_update_and_entities(self) -> None:
        number = 123456789012345678901
        entity = {"type": "bold", "offset": 0, "length": 2, "extra": number}
        message = {
            "message_id": 5,
            "chat": {"id": 9},
            "from": {"id": 7},
            "date": number,
            "voice": {"file_id": "abc", "file_size": number},
            "caption": "hi",
            "caption_entities": [None, entity],
        }
        payload = {"update_id": number, "message": message}
        (inbound,) = botapi.parse_telegram_webhook(payload, "tg")
        parts = botapi.parse_telegram_message(message)
        update = botapi.parse_telegram_update({"edited_message": message})
        self.assertEqual(inbound.raw_payload, payload)
        self.assertEqual(inbound.metadata["date"], number)
        self.assertEqual(parts.metadata["file_size"], number)
        self.assertEqual(parts.entities, [entity])
        self.assertEqual(update.message, message)
        entity["extra"] = 0
        self.assertEqual(inbound.raw_payload["message"]["caption_entities"][1]["extra"], number)
        self.assertEqual(parts.entities[0]["extra"], number)
        self.assertEqual(update.message["caption_entities"][1]["extra"], number)

    def test_large_integer_ids_stay_distinct_across_updates(self) -> None:
        number = 123456789012345678901
        keys = []
        for mid in (number, number + 1):
            message = {
                "message_id": mid,
                "chat": {"id": -number},
                "from": {"id": number},
                "text": "Hi",
            }
            (inbound,) = botapi.parse_telegram_webhook({"message": message}, "tg")
            keys.append(inbound.idempotency_key)
            self.assertEqual(inbound.provider_message_id, str(mid))
            self.assertEqual(inbound.sender_id, str(number))
            self.assertEqual(botapi.parse_telegram_message(message).message_id, str(mid))
            query = {"id": "x", "message": message}
            callback = botapi.parse_telegram_callback(query)
            self.assertEqual(callback.message_id, mid)
            self.assertEqual(callback.chat_id, str(-number))
            self.assertEqual(
                botapi.parse_telegram_update({"callback_query": query}).callback, callback
            )
        self.assertEqual(keys, [f"-{number}:{number}", f"-{number}:{number + 1}"])


class EitherConfigurationTests(unittest.IsolatedAsyncioTestCase):
    # RoomKit's own configuration builds the same provider as the package's,
    # for a host that moves from RoomKit's provider.
    async def test_roomkit_s_configuration_builds_the_provider(self) -> None:
        built = botapi.TelegramBot(RoomKitTelegramConfig(bot_token="placeholder-not-a-key"))
        self.assertEqual(built.name, "TelegramBotProvider")
        with self.assertRaises(ValueError):
            built.verify_signature(b"{}", "secret")
        await built.close()

    # The Bot API alone is no RoomKit provider, and shares the secret a
    # registered webhook makes the one the provider checks.
    async def test_the_bot_api_alone_is_no_provider(self) -> None:
        api = botapi.TelegramBotAPI(botapi.TelegramConfig(bot_token="placeholder-not-a-key"))
        self.assertFalse(hasattr(api, "send") or hasattr(api, "name"))
        await api.close()


if __name__ == "__main__":
    unittest.main()
