"""RoomKit video adapter for the native Apple Vision provider."""

import json
from typing import Any

from roomkit.video import VideoFrame, VisionProvider, VisionResult

from roomkit_providers import _native


class AppleVisionOCR(VisionProvider):
    """Recognize a selected RGB frame. Rectangles use top-left pixel coordinates."""

    def __init__(self) -> None:
        self._provider = _native.AppleVision()

    async def warmup(self) -> None:
        await self._provider.warmup()

    async def analyze_frame(
        self,
        frame: VideoFrame,
        *,
        prompt: str | None = None,
        response_schema: dict[str, Any] | None = None,
    ) -> VisionResult:
        if response_schema is not None:
            raise ValueError("Apple Vision OCR does not accept a response schema")
        if (
            frame.codec != "raw_rgb24"
            or not (1 <= frame.width <= 8192 and 1 <= frame.height <= 8192)
            or len(frame.data) != frame.width * frame.height * 3
        ):
            raise ValueError("Expected a packed RGB24 frame")
        text, metadata = await self._provider.analyze(
            frame.data, frame.codec, frame.width, frame.height, frame.sequence
        )
        return VisionResult(description=text, text=text, metadata=json.loads(metadata))

    async def close(self) -> None:
        await self._provider.close()
