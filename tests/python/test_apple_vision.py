"""Test the local Vision contract without recording a real display."""

import asyncio
import json
import shutil
import sys
import unittest
from unittest.mock import AsyncMock, Mock, patch

from roomkit.video import VideoFrame
from roomkit_providers.vision import AppleVisionOCR


class AppleVisionTests(unittest.IsolatedAsyncioTestCase):
    async def test_result_is_scoped_to_input_and_interrupt_discards_worker(self):
        ocr = AppleVisionOCR()
        block = {"text": "RBC", "rect": [2, 4, 10, 12], "confidence": 0.9}
        pipe = asyncio.StreamReader()
        pipe.feed_data(json.dumps([block]).encode() + b"\n")
        worker = Mock(stdout=pipe, returncode=None, wait=AsyncMock())
        worker.stdin.drain = AsyncMock()
        frame = VideoFrame(bytes(32 * 32 * 3), width=32, height=32, codec="raw_rgb24", sequence=42)
        with patch("asyncio.create_subprocess_exec", return_value=worker) as start:
            view = await ocr.analyze_frame(frame)
            self.assertEqual(view.text, "RBC")
            self.assertEqual(view.metadata, {"blocks": [block], "sequence": 42})
            next_frame = asyncio.create_task(ocr.analyze_frame(frame))
            await asyncio.sleep(0)
            next_frame.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await next_frame
            start.assert_awaited_once()
            worker.kill.assert_called_once()
            await ocr.close()

    async def test_reject_malformed_frame_before_startup(self):
        with self.assertRaises(ValueError):
            await AppleVisionOCR().analyze_frame(VideoFrame(b"not pixels"))

    @unittest.skipUnless(sys.platform == "darwin" and shutil.which("xcrun"), "macOS Vision")
    async def test_native_vision_accepts_raw_frames(self):
        ocr = AppleVisionOCR()
        self.addAsyncCleanup(ocr.close)
        await ocr.warmup()
        result = await ocr.analyze_frame(
            VideoFrame(bytes(120 * 60 * 3), width=120, height=60, codec="raw_rgb24")
        )
        self.assertEqual(result.metadata["blocks"], [])
