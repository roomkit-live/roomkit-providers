"""Bridge a local RGB frame analyzer to RoomKit's video pipeline."""

import json
from typing import Any, ClassVar

from roomkit.video import VideoFrame, VisionProvider, VisionResult

from .. import _native, _process
from ._config import Config


class Provider[C: Config](VisionProvider):
    """A native vision session for a sequence of selected frames."""

    _configured_by: ClassVar[type[Config]]

    def __init_subclass__(cls, *, config: type[Config] | None = None) -> None:
        super().__init_subclass__()
        if config is not None:
            cls._configured_by = config

    def __init__(self) -> None:
        _process.start()
        self._provider = _native._VisionProvider(self._configured_by._vendor)

    async def warmup(self) -> None:
        _process.enter()
        await self._provider.warmup()

    async def analyze_frame(
        self,
        frame: VideoFrame,
        *,
        prompt: str | None = None,
        response_schema: dict[str, Any] | None = None,
    ) -> VisionResult:
        _process.enter()
        if response_schema is not None:
            raise ValueError("This vision provider does not accept a response schema")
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
        _process.enter()
        await self._provider.close()
