"""Exercise browser video over an ASGI connection without requiring FastAPI."""

from __future__ import annotations

import json
import struct
import sys
import unittest
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock, patch

from roomkit_providers.video import WebSocketVideoBackend, mount_websocket_video


class BrowserVideoTests(unittest.IsolatedAsyncioTestCase):
    async def test_malformed_configuration_preserves_last_good_size_and_session(self):
        app = Mock()
        backend = WebSocketVideoBackend()
        ready, frames, disconnected = [], [], []
        backend.on_session_ready(ready.append)
        backend.on_video_received(lambda session, frame: frames.append((session, frame)))
        backend.on_client_disconnected(disconnected.append)

        fastapi = SimpleNamespace(WebSocket=object, WebSocketDisconnect=ConnectionError)
        with patch.dict(sys.modules, {"fastapi": fastapi}):
            mount_websocket_video(app, backend)
        path, handler = app.router.add_websocket_route.call_args.args
        self.assertEqual(path, "/video/ws")
        socket = AsyncMock()
        socket.receive.side_effect = [
            {"text": json.dumps({"type": "config", "width": 2, "height": "1"})},
            {"text": "[]"},
            {"text": json.dumps({"type": "config", "width": 900, "height": "invalid"})},
            {"text": json.dumps({"type": "config", "height": -1})},
            {"bytes": struct.pack(">BI", 5, 42) + bytes(6)},
            {"type": "websocket.disconnect"},
        ]
        await handler(socket)
        socket.accept.assert_awaited_once()
        self.assertEqual(len(frames), 1)
        session, frame = frames[0]
        self.assertEqual(ready, [session])
        self.assertEqual(disconnected, [session])
        self.assertIsNone(backend.get_session(session.id))
        self.assertEqual((frame.width, frame.height), (2, 1))
        self.assertEqual((frame.codec, frame.sequence, frame.keyframe), ("raw_rgb24", 42, True))
