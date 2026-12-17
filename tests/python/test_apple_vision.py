"""Test the local Vision contract without recording a real display."""

import asyncio
import json
import shutil
import sys
import unittest
from unittest.mock import AsyncMock, patch

from roomkit.video import VideoFrame
from roomkit_providers import _native, vision
from roomkit_providers.vision.apple import AppleVisionOCR


class AppleVisionTests(unittest.IsolatedAsyncioTestCase):
    def test_exports_the_registered_provider(self):
        self.assertIs(vision.AppleVisionOCR, AppleVisionOCR)
        self.assertIn("apple", _native._vision_vendors)
        with self.assertRaisesRegex(ValueError, "unknown vision provider"):
            _native._VisionProvider("unregistered")

    async def test_forwards_frames_and_cancellation_to_rust(self):
        block = {"text": "RBC", "rect": [2, 4, 10, 12], "confidence": 0.9}
        binding = AsyncMock()
        binding.analyze.return_value = ("RBC", json.dumps({"blocks": [block], "sequence": 42}))
        with patch.object(_native, "_VisionProvider", return_value=binding) as factory:
            ocr = AppleVisionOCR()
        factory.assert_called_once_with("apple")
        frame = VideoFrame(bytes(32 * 32 * 3), width=32, height=32, codec="raw_rgb24", sequence=42)
        with self.assertRaisesRegex(ValueError, "response schema"):
            await ocr.analyze_frame(frame, response_schema={})
        binding.analyze.assert_not_awaited()
        result = await ocr.analyze_frame(frame)
        binding.analyze.assert_awaited_once_with(frame.data, "raw_rgb24", 32, 32, 42)
        self.assertEqual(result.metadata, {"blocks": [block], "sequence": 42})
        binding.analyze.side_effect = asyncio.CancelledError()
        with self.assertRaises(asyncio.CancelledError):
            await ocr.analyze_frame(frame)
        await ocr.close()
        binding.close.assert_awaited_once()

    async def test_reject_malformed_frame_before_startup(self):
        with self.assertRaises(ValueError):
            await AppleVisionOCR().analyze_frame(VideoFrame(b"not pixels"))
        with self.assertRaises(ValueError):
            await AppleVisionOCR().analyze_frame(
                VideoFrame(bytes(8193 * 3), width=8193, height=1, codec="raw_rgb24")
            )

    @unittest.skipUnless(sys.platform == "darwin" and shutil.which("xcrun"), "macOS Vision")
    async def test_native_vision_accepts_raw_frames(self):
        ocr = AppleVisionOCR()
        self.addAsyncCleanup(ocr.close)
        await ocr.warmup()
        result = await ocr.analyze_frame(
            VideoFrame(bytes(120 * 60 * 3), width=120, height=60, codec="raw_rgb24")
        )
        self.assertEqual(result.metadata["blocks"], [])
