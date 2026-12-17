"""Local macOS OCR with a persistent Apple Vision process."""

import asyncio
import json
import struct
from pathlib import Path
from typing import Any

from roomkit.video import VideoFrame, VisionProvider, VisionResult


class AppleVisionOCR(VisionProvider):
    """Recognize a selected RGB frame. Rectangles use top-left pixel coordinates."""

    def __init__(self) -> None:
        self._worker: asyncio.subprocess.Process | None = None
        self._lock = asyncio.Lock()

    async def _start(self) -> asyncio.subprocess.Process:
        if self._worker is None:
            self._worker = await asyncio.create_subprocess_exec(
                "xcrun",
                "swift",
                str(Path(__file__).with_suffix(".swift")),
                stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE,
                limit=256 * 1024,
                start_new_session=True,
            )
        return self._worker

    async def warmup(self) -> None:
        """Start the helper before the first speech event."""
        async with asyncio.timeout(12):
            await self.analyze_frame(
                VideoFrame(bytes(96 * 96 * 3), codec="raw_rgb24", width=96, height=96)
            )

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
            or max(frame.width, frame.height) > 8192
            or len(frame.data) != frame.width * frame.height * 3
        ):
            raise ValueError("Expected a packed RGB24 image up to 8192 by 8192 pixels")
        async with self._lock:
            worker = await self._start()
            assert worker.stdin is not None and worker.stdout is not None
            try:
                worker.stdin.write(struct.pack(">II", frame.width, frame.height))
                worker.stdin.write(frame.data)
                await worker.stdin.drain()
                blocks = json.loads(await worker.stdout.readline())
                if not isinstance(blocks, list):
                    raise RuntimeError("Vision recognition failed")
            except BaseException:
                # An interrupted exchange may leave an unread answer for the next frame.
                await self._shutdown()
                raise
        text = "\n".join(block["text"] for block in blocks)
        return VisionResult(
            description=text, text=text, metadata={"sequence": frame.sequence, "blocks": blocks}
        )

    async def _shutdown(self) -> None:
        worker, self._worker = self._worker, None
        if worker is not None:
            if worker.stdin:
                worker.stdin.close()
            if worker.returncode is None:
                try:
                    worker.kill()
                except ProcessLookupError:
                    pass
            await worker.wait()

    async def close(self) -> None:
        async with self._lock:
            await self._shutdown()
