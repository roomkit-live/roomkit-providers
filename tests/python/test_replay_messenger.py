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
# the client's words of a connection that failed, the token a refusal
# repeats handed on without it, and an answer of success Python's own
# reader raises on, which the provider fails in its own words. A data: URI
# of text, which roomkit-rs at the pinned revision reads as base64, where
# Python reads percent-encoded text (RFC 2397): roomkit-rs reads it so since
# RMK-2407, and the bump of the pin to it replays these cases as Python.
FACEBOOK = MessengerReplays(
    vendor="facebook",
    provider=facebook.FacebookMessenger,
    config=facebook.MessengerConfig,
    module=facebook,
    sends={
        "refused": ["the result"],
        "lost_midway": ["the result"],
        "a_refusal_that_repeats_the_token": ["the result"],
        "a_data_uri_of_percent_encoded_text": [
            "0 requests sent, where Python sent 1",
            "the measures",
            "the result",
        ],
        "a_data_uri_of_text_that_reads_as_base64": ["request 0: its body"],
        **dict.fromkeys(
            [
                "a_message_id_that_is_no_text",
                "an_answer_that_is_a_list",
                "an_answer_that_is_no_json",
                "an_empty_answer",
            ],
            ["a "],
        ),
    },
)


class EverySendReplaysAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_facebook(self) -> None:
        counts, wrong = await every_send(FACEBOOK)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 70, "named": 9})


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


if __name__ == "__main__":
    unittest.main()
