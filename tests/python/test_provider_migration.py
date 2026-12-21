"""Direct provider imports work without calling any legacy SDK clients."""

import asyncio
import hmac
import sys
import unittest
from types import SimpleNamespace
from unittest.mock import AsyncMock, MagicMock, patch
from urllib.parse import parse_qs

import httpx2
from fake_endpoint import Fake, Whole
from http_replay import event_of
from roomkit import classifiers
from roomkit_providers.classifiers.gemini import GeminiClassifier
from roomkit_providers.classifiers.jev import JevClassifier
from roomkit_providers.classifiers.openai import OpenAIClassifier
from roomkit_providers.classifiers.system_one import SystemOneClassifier
from roomkit_providers.http.webhook import HTTPProviderConfig, WebhookHTTP
from roomkit_providers.whatsapp.twilio import TwilioConfig, TwilioWhatsApp


def message():
    return event_of({"content": {"type": "text", "body": "Hello"}, "metadata": {}})


class Migration(unittest.IsolatedAsyncioTestCase):
    async def test_twilio_routing(self):
        async with Fake() as fake:
            for service in (None, "MGsender"):
                fake.answer(Whole(201, {}, b'{"sid":"SMsent"}'))
                provider = TwilioWhatsApp(
                    TwilioConfig(
                        account_sid="ACtest",
                        auth_token="test",
                        from_number="+12345678900",
                        messaging_service_sid=service,
                        api_base_url=f"http://127.0.0.1:{fake.port}",
                    )
                )
                self.addAsyncCleanup(provider.close)
                result = await provider.send(message(), "whatsapp:+12345678901")
                self.assertTrue(result.success, result.error)
                fields = parse_qs(fake.seen[0].body.decode())
                self.assertEqual(fields["To"], ["whatsapp:+12345678901"])
                if service:
                    self.assertEqual(fields["MessagingServiceSid"], [service])
                    self.assertNotIn("From", fields)
                else:
                    self.assertEqual(fields["From"], ["whatsapp:+12345678900"])

    async def test_custom_transport_signs_and_does_not_follow_redirects(self):
        seen = []

        async def receive(request):
            seen.append(request)
            return httpx2.Response(302, headers={"Location": "https://example.org/elsewhere"})

        config = HTTPProviderConfig(webhook_url="https://93.184.216.34/hook", secret="test")
        provider = WebhookHTTP(config, transport=httpx2.MockTransport(receive))
        self.addAsyncCleanup(provider.close)
        result = await provider.send(message(), "alice")
        self.assertFalse(result.success)
        self.assertEqual(len(seen), 1)
        self.assertEqual(
            seen[0].headers["X-RoomKit-Signature"],
            hmac.digest(b"test", seen[0].content, "sha256").hex(),
        )

    async def test_host_failures_stay_with_their_own_message(self):
        async def fail(request):
            if b"alice" in request.content:
                raise httpx2.ReadTimeout("sensitive URL")
            raise httpx2.ConnectError("sensitive URL")

        config = HTTPProviderConfig(webhook_url="https://93.184.216.34/hook")
        provider = WebhookHTTP(config, transport=httpx2.MockTransport(fail))
        self.addAsyncCleanup(provider.close)
        outcomes = await asyncio.gather(*(provider.send(message(), to) for to in ("alice", "bob")))
        self.assertEqual([r.error for r in outcomes], ["timeout", "ConnectError"])

    async def test_cancel_custom_transport(self):
        started = asyncio.Event()
        stopped = asyncio.Event()

        async def receive(request):
            started.set()
            try:
                await asyncio.Future()
            finally:
                stopped.set()

        provider = WebhookHTTP(
            HTTPProviderConfig(webhook_url="https://93.184.216.34/hook"),
            transport=httpx2.MockTransport(receive),
        )
        self.addAsyncCleanup(provider.close)
        task = asyncio.create_task(provider.send(message(), "alice"))
        await asyncio.wait_for(started.wait(), 5)
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await task
        await asyncio.wait_for(stopped.wait(), 5)

    async def test_borrowed_clients(self):
        answer = SimpleNamespace(answers={"ok": SimpleNamespace(type="noul", noul=0.8)})
        client = MagicMock()
        client.system_one = AsyncMock(return_value=answer)
        client.aio.decisions.create = AsyncMock(return_value=answer)
        client.post = AsyncMock(return_value={"answers": [{"name": "ok", "probability": 0.8}]})
        modules = {
            key: MagicMock()
            for key in (
                "openai",
                "typesafe_sdk",
                "google",
                "google.genai",
                "google.genai.decisions",
            )
        }
        for vendor in (JevClassifier, SystemOneClassifier, OpenAIClassifier, GeminiClassifier):
            with (
                self.subTest(vendor=vendor),
                patch.dict(sys.modules, modules),
                patch.dict(vars(classifiers), {vendor.__name__: None}),
            ):
                async with vendor(client=client, model="example") as provider:
                    answers = await provider.classify(
                        "text", {"ok": classifiers.YesNoQuestion("OK?")}
                    )
                self.assertEqual(answers["ok"], classifiers.YesNoAnswer(0.8))
        self.assertEqual(client.system_one.await_count, 2)
        client.post.assert_awaited_once()
        client.aio.decisions.create.assert_awaited_once()
        client.close.assert_not_called()
        client.aclose.assert_not_called()
