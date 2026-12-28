"""Exercise both synchronous avatar adapters without model weights."""

from __future__ import annotations

import asyncio
import struct
import sys
import unittest
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock, patch

import httpx2
import numpy as np
from roomkit.video import AvatarProvider
from roomkit_providers.video import MuseTalkAvatarProvider, WebSocketAvatarProvider
from roomkit_providers.video._musetalk_model import Model, _face_parser
from websockets.asyncio.server import serve


class RemoteAvatarTests(unittest.IsolatedAsyncioTestCase):
    async def test_proxy_prefix_and_binary_stream(self):
        paths = []
        chunks = []
        wire_frame = struct.pack("!HH", 1, 1) + bytes([12, 34, 56])

        async def stream(socket):
            paths.append(socket.request.path)
            async for chunk in socket:
                chunks.append(chunk)
                await socket.send(wire_frame[:-1])  # Reject incomplete RGB.
                await socket.send(wire_frame)
                await socket.send(b"")

        def respond(url, **kwargs):
            paths.append(httpx2.URL(url).path)
            return httpx2.Response(200, json={"fps": 24}, request=httpx2.Request("POST", url))

        with (
            patch.object(httpx2.AsyncClient, "post", new=AsyncMock(side_effect=respond)) as post,
            patch.dict("os.environ", {"NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1"}),
        ):
            async with serve(stream, "127.0.0.1", 0) as server:
                port = server.sockets[0].getsockname()[1]
                avatar = WebSocketAvatarProvider(f"http://127.0.0.1:{port}/demo/", timeout=2)
                self.assertIsInstance(avatar, AvatarProvider)
                await avatar.start(b"pic", width=1, height=1)
                try:
                    self.assertEqual(avatar.fps, 24)
                    payload = post.call_args.kwargs["json"]
                    self.assertEqual(payload["reference_image"], "cGlj")
                    self.assertEqual(payload["sample_rate"], 16000)
                    frames = await asyncio.to_thread(avatar.feed_audio, b"\x01\x00")
                    flushed = await asyncio.to_thread(avatar.flush)
                    for batch in (frames, flushed):
                        self.assertEqual([frame.data for frame in batch], [wire_frame[4:]])
                        self.assertEqual(batch[0].codec, "raw_rgb24")
                finally:
                    await avatar.stop()
        self.assertEqual(paths, ["/demo/start", "/demo/ws/stream", "/demo/stop"])
        self.assertEqual(chunks, [b"\x01\x00", b""])
        self.assertFalse(avatar.is_started)


class MuseTalkTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.avatar = MuseTalkAvatarProvider("model")
        image = np.zeros((2, 3, 3), dtype=np.uint8)
        self.requests = []

        def infer(audio, count, rate):
            self.requests.append((len(audio), count, rate))
            return [image] * count

        model = SimpleNamespace(_ref_image=image, infer=infer)
        with patch("roomkit_providers.video._musetalk.Model", return_value=model):
            await self.avatar.start(b"pic", width=3, height=2)

    async def test_short_chunks_keep_the_video_clock(self):
        self.assertIsInstance(self.avatar, AvatarProvider)
        idle = self.avatar.get_idle_frame()
        self.assertEqual((idle.width, idle.height), (3, 2))
        batches = [self.avatar.feed_audio(bytes(640)) for _ in range(50)]
        self.assertEqual(sum(map(len, batches)), 30)
        self.assertEqual(self.avatar.flush(), [])
        self.assertTrue(all(n >= 3200 and rate == 16000 for n, _, rate in self.requests))

    async def test_resample_before_whisper_and_flush_once(self):
        resample = Mock(return_value=np.zeros(640, dtype=np.float32))
        with patch.dict(sys.modules, {"librosa": SimpleNamespace(resample=resample)}):
            self.assertEqual(self.avatar.feed_audio(bytes(480), 24000), [])
            self.assertEqual(len(self.avatar.flush()), 1)
            self.assertEqual(self.avatar.flush(), [])
        self.assertEqual(resample.call_args.kwargs, {"orig_sr": 24000, "target_sr": 16000})
        self.assertEqual(self.requests, [(3200, 1, 16000)])

    async def test_stop_drops_buffered_audio_and_portrait(self):
        self.avatar.feed_audio(bytes(640))
        await self.avatar.stop()
        self.assertIsNone(self.avatar.get_idle_frame())
        self.assertEqual(self.avatar.flush(), [])
        self.assertEqual(self.avatar.feed_audio(bytes(640)), [])
        self.assertEqual(self.requests, [])

    async def test_face_crop_with_and_without_haar(self):
        face = Model.__new__(Model)
        face._bbox_shift = 0
        image = np.zeros((160, 200, 3), dtype=np.uint8)
        cv = SimpleNamespace(data=SimpleNamespace(haarcascades="models"))
        with patch.dict(sys.modules, {"cv2": cv}):
            self.assertEqual(face._detect_face_bbox(image), (20, 20, 180, 140))
            cv.CascadeClassifier = Mock()
            cv.COLOR_RGB2GRAY = 1
            cv.cvtColor = Mock()
            cascade = cv.CascadeClassifier.return_value
            cascade.empty.return_value = False
            cascade.detectMultiScale.return_value = [(20, 20, 60, 60)]
            self.assertEqual(face._detect_face_bbox(image), (5, 2, 95, 110))
            cascade.empty.return_value = True
            self.assertEqual(face._detect_face_bbox(image), (20, 20, 180, 140))

    async def test_face_parser_uses_embedded_backbone(self):
        torch = Mock()
        torch.load.return_value = {"cp.resnet.conv": 12, "other": 9}

        class Parser:
            def __init__(self):
                self.model_init()

            def model_init(self, resnet_path, model_pth):
                self.buffer = resnet_path
                self.path = model_pth

        with patch.dict(
            sys.modules,
            {"torch": torch, "musetalk.utils.face_parsing": SimpleNamespace(FaceParsing=Parser)},
        ):
            parser = _face_parser(self.avatar._musetalk_dir)
        self.assertTrue(torch.load.call_args.kwargs["weights_only"])
        torch.save.assert_called_once_with({"conv": 12}, parser.buffer)
        self.assertTrue(parser.path.endswith("79999_iter.pth"))
