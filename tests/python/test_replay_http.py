"""The recorded webhook cases replayed through the package's HTTP provider.

Each case of ``python_webhook_cases.json``, captured on RoomKit's own
``WebhookHTTPProvider``, is asked of the package's ``WebhookHTTP`` as
RoomKit's ``HTTPChannel`` asks it, against a local fake of the endpoint: the
requests sent, their signature, the result or the error given and the
measures written are Python's, as the Rust replay finds them. Each case of
``python_webhook_inbound_cases.json`` is asked of ``parse_http_webhook``:
the same message, or a failure where Python fails.

Every case given otherwise is named, with the start of each difference, as
the Rust replay names it.
"""

from __future__ import annotations

import json
import unittest
from typing import Any

from fake_endpoint import Fake
from http_replay import HttpReplays, event_of, every_send, received, replaying
from pydantic import ValidationError
from replay_cases import reply_of
from roomkit.models.event import RoomEvent
from roomkit.providers.http import HTTPProviderConfig as RoomKitHTTPProviderConfig
from roomkit_providers.http import webhook
from sms_replay import every_case

# The sends the Rust replay names, for the same reasons: a refused
# connection the fake serves as one closed, an answer that holds NaN, which is no JSON
# and names no id, and a header's value past ASCII, which Python lets out of
# send as httpx2's UnicodeEncodeError, and the provider refuses before any
# request, as a failed result.
WEBHOOK = HttpReplays(
    vendor="webhook",
    provider=webhook.WebhookHTTP,
    config=webhook.HTTPProviderConfig,
    module=webhook,
    sends={
        "a_message_id_that_is_nan": ["the result"],
        "nan_elsewhere_in_the_answer": ["the result"],
        "a_configured_header_beyond_ascii": ["a "],
    },
)

# A public address, written as one: its check asks no resolver.
PUBLIC_URL = "https://93.184.216.34/hook"


class EverySendReplaysAsPython(unittest.IsolatedAsyncioTestCase):
    async def test_webhook(self) -> None:
        counts, wrong = await every_send(WEBHOOK)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 70, "named": 3})


class EveryWebhookIsReadAsPython(unittest.TestCase):
    def test_opaque_fields_keep_exact_numbers_and_do_not_alias_the_request(self) -> None:
        for number in (10**28 + 1, 10**310 + 1):
            with self.subTest(digits=len(str(number))):
                fields = {"ids": [number]}
                body = {"sender_id": "u", "metadata": fields, "other": number}
                message = webhook.parse_http_webhook(body, "http")
                fields["ids"].clear()
                self.assertEqual(message.metadata, {"ids": [number]})
                self.assertEqual(message.raw_payload["other"], number)
                message.metadata["ids"].clear()
                self.assertEqual(message.raw_payload["metadata"], {"ids": [number]})

    def test_only_json_objects_are_accepted(self) -> None:
        for payload in ([], "example", None, {"sender_id": "a", "metadata": {"bad": object()}}):
            with self.subTest(payload=payload), self.assertRaises(TypeError):
                webhook.parse_http_webhook(payload, "http")
        with self.assertRaises(ValueError):
            webhook.parse_http_webhook({"sender_id": "a", "metadata": []}, "http")
        with self.assertRaises(ValueError):
            webhook.parse_http_webhook({"sender_id": "a", "extra": float("nan")}, "http")

    def test_webhooks(self) -> None:
        counts, wrong = every_case(WEBHOOK, "inbound", received, WEBHOOK.webhooks)
        self.assertEqual(wrong, [])
        self.assertEqual(counts, {"as Python": 18})


class EitherConfigurationTests(unittest.IsolatedAsyncioTestCase):
    def test_the_form_is_roomkit_s(self) -> None:
        # The same members, in the same order, with the same defaults.
        ours = webhook.HTTPProviderConfig(webhook_url=PUBLIC_URL).model_dump(mode="json")
        theirs = RoomKitHTTPProviderConfig(webhook_url=PUBLIC_URL).model_dump(mode="json")
        self.assertEqual(list(ours), list(theirs))
        self.assertEqual(ours, theirs)

    # RoomKit's own configuration builds the same provider as the package's,
    # for a host that moves from RoomKit's provider; the package's refuses
    # a URL to this machine in the words of RoomKit's, and shows no secret.
    async def test_roomkit_s_configuration_builds_the_provider(self) -> None:
        given = RoomKitHTTPProviderConfig(webhook_url=PUBLIC_URL, secret="placeholder-secret")
        built = webhook.WebhookHTTP(given)
        self.assertEqual(built.name, "WebhookHTTPProvider")
        self.assertIs(built.config, given)
        await built.close()
        with self.assertRaises(ValidationError) as raised:
            webhook.HTTPProviderConfig(webhook_url="http://127.0.0.1:8080/hook")
        self.assertIn("webhook_url rejected: URL host '127.0.0.1'", str(raised.exception))
        # A name is resolved by the system's resolver, outside a replay: one
        # that resolves to nothing (a reserved name) is refused too.
        with self.assertRaises(ValidationError) as raised:
            webhook.HTTPProviderConfig(webhook_url="https://nowhere.invalid/hook")
        self.assertIn(
            "webhook_url rejected: URL host 'nowhere.invalid' did not resolve to any address",
            str(raised.exception),
        )
        shown = repr(
            webhook.HTTPProviderConfig(
                webhook_url=f"{PUBLIC_URL}/placeholder-path-token",
                secret="placeholder-secret",
                headers={"Authorization": "Bearer placeholder-token"},
            )
        )
        for hidden in ("placeholder-secret", "placeholder-token", "placeholder-path-token"):
            self.assertNotIn(hidden, shown)

    def test_a_configuration_derived_from_either_is_refused(self) -> None:
        # A class derived from a configuration belongs to another provider.
        class Derived(RoomKitHTTPProviderConfig):
            pass

        with self.assertRaises(TypeError):
            webhook.WebhookHTTP(Derived(webhook_url=PUBLIC_URL))


class Shaped(webhook.WebhookHTTP):
    """A host's subclass, as RoomKit's documentation shows one: its own body
    and its own signature, read from its configuration."""

    def build_payload(self, event: RoomEvent, to: str, text: str) -> dict[str, Any]:
        return {"text": f"{to}: {text}", "room": event.room_id}

    def build_headers(self, body: str) -> dict[str, str]:
        return {"Content-Type": "application/json", "X-Signed": f"{len(body)}"}


class SubclassTests(unittest.IsolatedAsyncioTestCase):
    # What a subclass builds is what is posted: the body as Python's JSON
    # writer writes it, the headers as it states them, and nothing of the
    # envelope or of its signature.
    async def test_a_subclass_shapes_what_is_posted(self) -> None:
        async with Fake() as fake:
            with replaying(WEBHOOK, fake.port):
                provider = Shaped(webhook.HTTPProviderConfig(webhook_url=PUBLIC_URL, secret="s"))
            fake.answer(reply_of({"status": 200, "headers": {}, "json": {"message_id": 7}}))
            event = event_of({"content": {"type": "text", "body": "Héllo"}, "metadata": {}})
            result = await provider.send(event, "user-1")
            await provider.close()
            await fake.served()
            (seen,) = fake.seen
        self.assertEqual((result.success, result.provider_message_id), (True, "7"))
        # Named by its class, as RoomKit names a subclass of its provider.
        self.assertEqual(provider.name, "Shaped")
        body = json.dumps({"text": "user-1: Héllo", "room": "room-1"})
        self.assertEqual(seen.body, body.encode())
        self.assertEqual(seen.headers["x-signed"], str(len(body)))
        self.assertNotIn("x-roomkit-signature", seen.headers)


class LifetimeTests(unittest.IsolatedAsyncioTestCase):
    # Once closed, the provider refuses a send in the words of RoomKit's,
    # whose closed client refuses the request, and posts nothing.
    async def test_a_send_after_close_raises_as_roomkit_s(self) -> None:
        async with Fake() as fake:
            with replaying(WEBHOOK, fake.port):
                provider = webhook.WebhookHTTP(webhook.HTTPProviderConfig(webhook_url=PUBLIC_URL))
            await provider.close()
            event = event_of({"content": {"type": "text", "body": "Hi"}, "metadata": {}})
            with self.assertRaisesRegex(RuntimeError, "the client has been closed"):
                await provider.send(event, "user-1")
            await provider.close()
            self.assertEqual(fake.seen, [])


if __name__ == "__main__":
    unittest.main()
