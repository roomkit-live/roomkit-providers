"""Check conference and streaming adapters through their public Python imports."""

from __future__ import annotations

import asyncio
import json
import os
import secrets
import sys
import unittest
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock, patch

from roomkit.voice import VoiceSession
from roomkit_providers.conference import LiveKitConferenceBackend, LiveKitConfig
from roomkit_providers.sources import SSESource, WebSocketSource
from roomkit_providers.sources.websocket import default_json_parser
from roomkit_providers.voice import WebSocketRealtimeTransport


class ConferenceTest(unittest.IsolatedAsyncioTestCase):
    def test_optional_dependency(self):
        with patch.dict(sys.modules, {"livekit": None}):
            with self.assertRaisesRegex(ImportError, r"roomkit-providers\[livekit\]"):
                LiveKitConferenceBackend()

    async def test_connection_settings_and_room(self):
        client = SimpleNamespace(room=SimpleNamespace(create_room=AsyncMock()), aclose=AsyncMock())
        api = SimpleNamespace(
            LiveKitAPI=Mock(return_value=client), CreateRoomRequest=SimpleNamespace
        )
        config = LiveKitConfig(url="ws://localhost:7880", api_secret=secrets.token_hex(32))
        self.assertNotIn(config.api_secret, repr(config))
        with (
            patch.dict(sys.modules, {"livekit": SimpleNamespace(api=api, rtc=Mock())}),
            patch.dict(os.environ, LIVEKIT_URL="ws://unused", LIVEKIT_API_KEY="sample"),
        ):
            backend = LiveKitConferenceBackend(config)
        api.LiveKitAPI.assert_not_called()
        await backend.ensure_room("r", metadata={"topic": "news"})
        api.LiveKitAPI.assert_called_once_with(config.url, "sample", config.api_secret)
        request = client.room.create_room.await_args.args[0]
        self.assertEqual(request.name, "r")
        self.assertEqual(json.loads(request.metadata), {"roomkit": {"topic": "news"}})
        await backend.close()
        await backend.close()
        client.aclose.assert_awaited_once()


class StreamingTest(unittest.IsolatedAsyncioTestCase):
    def test_source_names_hide_credentials(self):
        for source, scheme in ((WebSocketSource, "wss"), (SSESource, "https")):
            with self.subTest(scheme=scheme):
                url = f"{scheme}://reader:password@example.test:8443/events?token=private"
                name = source(url, "input").name
                self.assertIn("example.test:8443/events", name)
                self.assertNotIn("password", name)
                self.assertNotIn("private", name)
                invalid = source(url.replace(":8443", ":bad"), "input")
                self.assertIn("<unparseable-url>", invalid.name)

    def test_websocket_parser(self):
        parser = default_json_parser("events")
        self.assertIsNone(parser(b"not JSON"))
        message = parser(b'{"sender_id":"user","text":"hello"}')
        self.assertEqual(
            (message.channel_id, message.sender_id, message.content.body),
            ("events", "user", "hello"),
        )

    async def test_resume_http_event_stream(self):
        requests = []

        async def send_event(reader, writer):
            requests.append(await reader.readuntil(b"\r\n\r\n"))
            writer.write(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
                b'id: 43\ndata: {"sender_id":"user","text":"hello"}\n\n'
            )
            await writer.drain()
            writer.close()
            await writer.wait_closed()

        emit = AsyncMock(return_value=SimpleNamespace(blocked=False))
        async with await asyncio.start_server(send_event, "127.0.0.1", 0) as server:
            port = server.sockets[0].getsockname()[1]
            source = SSESource(f"http://127.0.0.1:{port}/events", "events", last_event_id="42")
            await asyncio.wait_for(source.start(emit), timeout=5)
        self.assertIn(b"last-event-id: 42", requests[0].lower())
        self.assertEqual(source.last_event_id, "43")
        emit.assert_awaited_once()
        message = emit.await_args.args[0]
        self.assertEqual(
            (message.channel_id, message.external_id, message.content.body),
            ("events", "43", "hello"),
        )

    async def test_receive_pcm_frames(self):
        class Connection:
            async def __aiter__(self):
                yield b"\x00\x01"
                yield bytes(256 * 1024 + 1)
                yield '{"type":"audio","data":"AgM="}'

            async def close(self):
                pass

        backend = WebSocketRealtimeTransport()
        session = VoiceSession(id="s", room_id="r", participant_id="p", channel_id="voice")
        audio = []
        closed = asyncio.Event()
        backend.on_audio_received(lambda caller, block: audio.append((caller, block)))
        backend.on_client_disconnected(lambda caller: closed.set())
        try:
            await backend.accept(session, Connection())
            await asyncio.wait_for(closed.wait(), timeout=2)
            self.assertEqual(audio, [(session, b"\x00\x01"), (session, b"\x02\x03")])
        finally:
            await backend.close()
