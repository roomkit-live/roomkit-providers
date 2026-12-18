"""Exercise Chert through the built native extension on a loopback listener."""

from __future__ import annotations

import asyncio
import hashlib
import hmac
import json
import time
import unittest
from contextlib import aclosing
from unittest.mock import patch
from uuid import uuid4

from roomkit.models.event import EventSource, RoomEvent, TextContent
from roomkit.providers.ai import ProviderError
from roomkit_providers import _native
from roomkit_providers.imessage.chert import chert_provider

try:
    from roomkit import IMessageChannel, RoomKit
    from roomkit.providers.imessage import ChertConfig, ChertSharedConfig
except ImportError:
    IMessageChannel = None


class ChertTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.calls = []
        self.streams = []
        self.waiting = asyncio.Event()
        self.status = 200
        self.reply = {"message": {"id": "out", "status": "sent", "service": "imessage"}}
        self.server = await asyncio.start_server(self.handle, "127.0.0.1", 0)
        self.port = self.server.sockets[0].getsockname()[1]

    async def asyncTearDown(self):
        self.server.close()
        await self.server.wait_closed()

    async def handle(self, reader, writer):
        head = await reader.readuntil(b"\r\n\r\n")
        request, *fields = head.decode().strip().split("\r\n")
        headers = dict(line.lower().split(": ", 1) for line in fields)
        sent = await reader.readexactly(int(headers.get("content-length", 0)))
        self.calls.append((request, headers, json.loads(sent) if sent else None))
        if self.streams == [None]:
            self.waiting.set()
            await reader.read()
            writer.close()
            await writer.wait_closed()
            return
        if self.streams:
            body = self.streams.pop(0).encode()
            mime = "text/event-stream"
        else:
            body = json.dumps(self.reply).encode()
            mime = "application/json"
        writer.write(
            f"HTTP/1.1 {self.status} Reply\r\nContent-Length: {len(body)}\r\n"
            f"Content-Type: {mime}\r\nConnection: close\r\n\r\n".encode()
            + body
        )
        await writer.drain()
        writer.close()
        await writer.wait_closed()

    @staticmethod
    def event():
        return RoomEvent(
            room_id="room",
            source=EventSource(channel_id="web", channel_type="websocket"),
            content=TextContent(body="Bonjour !"),
        )

    async def test_dedicated_send_and_refusal(self):
        sender = _native._ChertIMessage.dedicated("tenant", "example", None, 5, 2)
        sender = sender._replaying(self.port)
        event = self.event()
        result = json.loads(await sender.send(event.model_dump_json(), "chat-23"))
        self.assertTrue(result["success"])
        self.assertEqual(result["provider_message_id"], "out")
        request, headers, data = self.calls[0]
        self.assertEqual(request, "POST /api/v1/chats/chat-23/messages HTTP/1.1")
        self.assertEqual(headers["x-chert-tenant"], "tenant")
        self.assertNotIn("x-chert-project-id", headers)
        self.assertEqual(data["message"]["parts"], [{"type": "text", "value": "Bonjour !"}])
        self.status = 503
        failed = json.loads(await sender.send(event.model_dump_json(), "chat-23"))
        self.assertFalse(failed["success"])
        self.assertFalse(failed["metadata"]["retryable"])
        self.assertEqual(len(self.calls), 2)
        self.assertEqual(self.calls[1][2], data)

    async def test_shared_roster_and_idempotency(self):
        line, project = str(uuid4()), str(uuid4())
        sender = _native._ChertIMessage.shared(
            project, line, "ftk_example", {"invité": "+12025550100"}, 5, 2
        )._replaying(self.port)
        self.reply = {"data": {"id": "one", "state": "unknown"}}
        event = self.event()
        refused = json.loads(await sender.send(event.model_dump_json(), "other"))
        self.assertEqual(refused["error"], "unknown_contact")
        self.assertFalse(self.calls)
        result = json.loads(await sender.send(event.model_dump_json(), "invité"))
        self.assertFalse(result["success"])
        self.assertFalse(result["metadata"]["retryable"])
        self.assertEqual(result["provider_message_id"], "one")
        request, headers, data = self.calls[0]
        self.assertEqual(request, "POST /api/v1/shared-messages HTTP/1.1")
        self.assertNotIn("x-chert-tenant", headers)
        self.assertEqual(headers["x-chert-project-id"], project)
        scope = json.dumps(
            [event.room_id, event.id, f"{line}/invité"], ensure_ascii=False, separators=(",", ":")
        )
        self.assertEqual(headers["idempotency-key"], hashlib.sha256(scope.encode()).hexdigest())
        self.assertEqual(data, {"recipient": "+12025550100", "line_id": line, "text": "Bonjour !"})

    async def test_signature_checks_raw_bytes_and_timestamp(self):
        sender = _native._ChertIMessage.dedicated("tenant", "example", "subscription", 5, 2)
        raw = b'{"text":"test"}'
        for offset in (0, -310, 310):
            stamp = str(int(time.time()) + offset)
            mac = hmac.digest(b"subscription", stamp.encode() + b"." + raw, "sha256")
            signature = f"t={stamp},v1={mac.hex()}"
            self.assertEqual(sender.verify_signature(raw, signature), offset == 0)
            self.assertFalse(sender.verify_signature(raw + b" ", signature))

    @unittest.skipIf(IMessageChannel is None, "RoomKit predates RFC A.19")
    async def test_roomkit_channel_to_native_delivery(self):
        for config in (
            ChertConfig(tenant="tenant", signing_secret="example"),
            ChertSharedConfig(
                project_id=uuid4(),
                line_id=uuid4(),
                api_key="ftk_example",
                contacts={"guest": "+12025550100"},
            ),
        ):
            provider = chert_provider(config)
            provider._sender = provider._sender._replaying(self.port)
            kit = RoomKit()
            kit.register_channel(IMessageChannel("line", provider=provider))
            try:
                room = await kit.create_room()
                await kit.attach_channel(room.id, "line", metadata={"imessage_chat_id": "guest"})
                await kit.post(room.id, "Bonjour !")
            finally:
                await kit.close()
        self.assertEqual(len(self.calls), 2)

    def native(self, config):
        with patch("httpx2.AsyncClient", side_effect=AssertionError("unexpected Python client")):
            provider = chert_provider(config)
        provider._sender = provider._sender._replaying(self.port)
        self.addAsyncCleanup(provider.close)
        return provider

    @staticmethod
    def incoming():
        return {
            "partner_id": "tenant",
            "event_type": "message.received",
            "event_id": "evt-4",
            "data": {
                "chat": {"is_group": False, "id": "chat-23"},
                "message": {
                    "id": "in-1",
                    "direction": "inbound",
                    "sender_handle": {"is_me": False, "handle": "guest@example.org"},
                    "parts": [{"type": "text", "value": "Bonjour"}, {"type": "media"}],
                },
            },
        }

    @unittest.skipIf(IMessageChannel is None, "RoomKit predates RFC A.19")
    async def test_signed_webhook_and_deduplication(self):
        provider = self.native(
            ChertConfig(tenant="tenant", signing_secret="example", webhook_secret="subscription")
        )

        def decode(data):
            payload = json.dumps(data).encode()
            stamp = str(int(time.time()))
            mac = hmac.digest(b"subscription", stamp.encode() + b"." + payload, "sha256")
            return provider.webhook(payload, f"t={stamp},v1={mac.hex()}", channel_id="line")

        msg = decode(self.incoming())
        self.assertEqual(msg.sender_id, "guest@example.org")
        self.assertEqual(msg.metadata, {"chat_id": "chat-23"})
        self.assertEqual(msg.raw_payload, self.incoming())
        self.assertEqual(msg.provider_message_id, "in-1")
        self.assertEqual(msg.idempotency_key, "evt-4")
        self.assertIsNone(decode({**self.incoming(), "partner_id": "foreign"}))
        for field, value in (
            ("direction", "outbound"),
            ("sender_handle", {"is_me": True, "handle": "self@example.org"}),
            ("parts", [{"type": "media"}]),
        ):
            ignored = self.incoming()
            ignored["data"]["message"][field] = value
            self.assertIsNone(decode(ignored), field)
        group = self.incoming()
        group["data"]["chat"]["is_group"] = True
        self.assertIsNone(decode(group))
        with self.assertRaisesRegex(ValueError, "signature"):
            provider.webhook(b"not JSON", "bad", channel_id="line")
        kit = RoomKit()
        self.addAsyncCleanup(kit.close)
        kit.register_channel(IMessageChannel("line", provider=provider))
        result = await kit.process_inbound(msg)
        self.assertTrue((await kit.process_inbound(msg)).duplicate)
        await kit.post(result.event.room_id, "Answer")
        self.assertEqual(len(self.calls), 1)
        self.assertEqual(self.calls[0][0], "POST /api/v1/chats/chat-23/messages HTTP/1.1")

    @unittest.skipIf(IMessageChannel is None, "RoomKit predates RFC A.19")
    async def test_initial_message_then_read_status(self):
        provider = self.native(ChertConfig(tenant="tenant", signing_secret="example"))
        self.reply = {"message_id": "out", "status": "queued", "chat_id": "chat-1"}
        first = await provider.send_to_handle(
            self.event(), "guest@example.org", phone_line_id="line"
        )
        self.assertTrue(first.success)
        self.assertEqual(first.metadata["chat_id"], "chat-1")
        self.assertEqual(self.calls[0][0], "POST /api/v1/send HTTP/1.1")
        self.assertEqual(self.calls[0][2]["phone_line_id"], "line")
        self.reply = {"message": {"id": "out", "status": "sent"}}
        status = await provider.message_status(first.provider_message_id)
        self.assertEqual(status.metadata["status"], "sent")
        self.assertEqual(self.calls[1][0], "GET /api/v1/messages/out HTTP/1.1")
        with self.assertRaises(ProviderError):
            await provider.message_status("../send")
        self.assertEqual(len(self.calls), 2)
        self.status = 403
        with self.assertRaises(ProviderError) as failure:
            await provider.message_status("out")
        self.assertEqual(failure.exception.status_code, 403)

    @unittest.skipIf(IMessageChannel is None, "RoomKit predates RFC A.19")
    async def test_shared_polls_only_the_selected_line_and_known_contacts(self):
        line = uuid4()
        provider = self.native(
            ChertSharedConfig(
                project_id=uuid4(),
                line_id=line,
                api_key="ftk_example",
                contacts={"guest": "+12025550100"},
            )
        )
        item = {
            "line_id": str(line),
            "direction": "inbound",
            "masked_recipient": "•••0100",
            "text": "Salut",
        }
        self.reply = {
            "data": {
                "items": [
                    {**item, "id": "second"},
                    {**item, "id": "echo", "direction": "outbound"},
                    {**item, "id": "other", "line_id": str(uuid4())},
                    {**item, "id": "unknown", "masked_recipient": "•••9999"},
                    {**item, "id": "first"},
                ]
            }
        }
        messages = await provider.inbox(channel_id="apple")
        self.assertEqual([m.external_id for m in messages], ["first", "second"])
        self.assertEqual(messages[0].metadata, {"chat_id": "guest"})
        self.assertEqual(messages[0].sender_id, "guest")
        self.assertEqual(messages[0].raw_payload, {**item, "id": "first"})
        self.assertEqual(self.calls[0][0], "GET /api/v1/shared-messages HTTP/1.1")
        self.reply = {"data": {}}
        with self.assertRaises(ProviderError):
            await provider.inbox(channel_id="apple")

    @unittest.skipIf(IMessageChannel is None, "RoomKit predates RFC A.19")
    async def test_sse_resumes_after_ttl_and_reports_unexpected_eof(self):
        provider = self.native(ChertConfig(tenant="tenant", signing_secret="example"))
        self.streams = [
            ": heartbeat\n\nevent: close\n"
            'data: {"reason":"ttl_reached","reconnect_with_since":"next"}\n\n',
            "data: " + json.dumps({"payload": self.incoming()}) + "\n\n",
        ]
        stream = await self.enterAsyncContext(
            aclosing(provider.events(channel_id="line", since="start"))
        )
        msg = await anext(stream)
        self.assertEqual(msg.metadata, {"chat_id": "chat-23"})
        self.assertEqual(msg.raw_payload, self.incoming())
        self.assertEqual(
            [r[0] for r in self.calls],
            [
                "GET /api/v1/events/stream?since=start HTTP/1.1",
                "GET /api/v1/events/stream?since=next HTTP/1.1",
            ],
        )
        with self.assertRaises(ProviderError):
            await anext(stream)

    @unittest.skipIf(IMessageChannel is None, "RoomKit predates RFC A.19")
    async def test_sse_stops_on_missing_or_stale_resume_cursor(self):
        provider = self.native(ChertConfig(tenant="tenant", signing_secret="example"))
        for cursor in (None, "start"):
            frame = {"reason": "ttl_reached", "reconnect_with_since": cursor}
            self.streams = ["event: close\ndata: " + json.dumps(frame) + "\n\n"]
            async with aclosing(provider.events(channel_id="line", since="start")) as stream:
                with self.assertRaises(ProviderError):
                    await anext(stream)
        self.assertEqual(len(self.calls), 2)

    @unittest.skipIf(IMessageChannel is None, "RoomKit predates RFC A.19")
    async def test_close_stops_a_waiting_event_stream(self):
        provider = self.native(ChertConfig(tenant="tenant", signing_secret="example"))
        self.streams = [None]
        async with asyncio.timeout(2), aclosing(provider.events(channel_id="line")) as stream:
            read = asyncio.create_task(anext(stream, None))
            await self.waiting.wait()
            await provider.close()
            self.assertIsNone(await read)
