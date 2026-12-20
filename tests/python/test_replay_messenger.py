"""The recorded Messenger cases replayed through the package's Messenger
provider.

Each case of ``python_messenger_cases.json``, captured on RoomKit's own
``FacebookMessengerProvider``, is asked of the package's provider as
RoomKit's ``MessengerChannel`` asks it, against a local fake of the Send
API: the requests sent, the result or the error given and the measures
written are Python's, as the Rust replay finds them. Each case of
``python_messenger_signature_cases.json`` is asked of its
``verify_signature``, and each of ``python_messenger_inbound_cases.json``
of ``parse_messenger_webhook``: the same decision and the same messages.

Every case given otherwise is named, with the start of each difference, as
the Rust replay names it.
"""

from __future__ import annotations

import unittest

from messenger_replay import MessengerReplays, every_send, received, verified
from roomkit.providers.messenger import MessengerConfig as RoomKitMessengerConfig
from roomkit_providers.messenger import facebook
from sms_replay import every_case

# A send the Rust replay names, for the same reasons as the SMS providers':
# a refused connection the fake serves as one closed, and the token a
# refusal repeats handed on without it.
FACEBOOK = MessengerReplays(
    vendor="facebook",
    provider=facebook.FacebookMessenger,
    config=facebook.MessengerConfig,
    module=facebook,
    sends={
        "a_refusal_that_repeats_the_token": ["the result"],
    },
)


class EverySendReplaysAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_facebook(self) -> None:
        counts, wrong = await every_send(FACEBOOK)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 85, "named": 1})


class EverySignatureAndWebhookIsAsPython(unittest.TestCase):
    def test_signatures(self) -> None:
        counts, wrong = every_case(FACEBOOK, "signature", verified, FACEBOOK.signatures)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 14})

    def test_webhooks(self) -> None:
        counts, wrong = every_case(FACEBOOK, "inbound", received, FACEBOOK.webhooks)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 28})


class EitherConfigurationTests(unittest.IsolatedAsyncioTestCase):
    # RoomKit's own configuration builds the same provider as the package's,
    # for a host that moves from RoomKit's provider.
    async def test_roomkit_s_configuration_builds_the_provider(self) -> None:
        built = facebook.FacebookMessenger(
            RoomKitMessengerConfig(page_access_token="placeholder-not-a-key")
        )
        self.assertEqual(built.name, "FacebookMessengerProvider")
        with self.assertRaises(ValueError):
            built.verify_signature(b"{}", "sha256=00")
        await built.close()


class MessengerAuditTests(unittest.TestCase):
    def test_each_event_keeps_its_own_exact_payload(self) -> None:
        # The message id is optional. A receipt between identical messages
        # must not shift the audit fields to another message.
        sequence = 123456789012345678901
        first = {"sender": {"id": "a"}, "message": {"text": "hi"}, "extra": {"sequence": sequence}}
        second = {
            "sender": {"id": "a"},
            "message": {"text": "hi"},
            "extra": {"sequence": sequence + 1},
        }
        first["timestamp"] = sequence
        first["recipient"] = {"id": sequence + 2}
        payload = {
            "entry": [
                {"messaging": [first, {"read": {"watermark": 1}}]},
                {"messaging": [{"message": {"attachments": []}}, second]},
            ]
        }
        messages = facebook.parse_messenger_webhook(payload, "fb")
        self.assertEqual(messages[0].metadata["timestamp"], sequence)
        self.assertEqual(messages[0].metadata["recipient_id"], sequence + 2)
        self.assertEqual([m.raw_payload for m in messages], [first, second])
        second["extra"]["sequence"] = 0
        self.assertEqual(messages[1].raw_payload["extra"]["sequence"], sequence + 1)


if __name__ == "__main__":
    unittest.main()
