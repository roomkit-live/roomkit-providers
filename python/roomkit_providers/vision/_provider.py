"""Bridge a local RGB frame analyzer to RoomKit's video pipeline."""

import json
from typing import Any, ClassVar

import httpx2
from roomkit.video import VideoFrame, VisionProvider, VisionResult

from .. import _native, _process
from ..llm._failure import failing_as_roomkit
from ..llm._transport import host_client, serving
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


class RemoteVision[C: Config](VisionProvider):
    """Shared session for remote models that accept a single JPEG per query."""

    _configured_by: ClassVar[type[Config]]

    def __init_subclass__(cls, *, config: type[Config]) -> None:
        super().__init_subclass__()
        cls._configured_by = config

    def __init__(
        self, config: C | None = None, *, transport: httpx2.AsyncBaseTransport | None = None
    ) -> None:
        if transport is not None and not isinstance(transport, httpx2.AsyncBaseTransport):
            raise TypeError("transport must be an httpx2.AsyncBaseTransport")
        own = type(self)._configured_by
        if config is None:
            config = own()
        if own._accepts_sdk(config):
            config = own(**{k: getattr(config, k) for k in own.model_fields})
        if type(config) is not own:
            raise TypeError("expected the provider's vision configuration")
        self._config = config
        self._transport = transport
        self._http: httpx2.AsyncClient | None = None
        self._session: _native._RemoteVision | None = None
        self._label = f"{own._vendor}-vision"

    @property
    def name(self) -> str:
        return f"{self._label}:{self._config.model}"

    @property
    def supports_response_schema(self) -> bool:
        return getattr(self._config, "supports_response_schema", True)

    def _client(self) -> _native._RemoteVision:
        if self._session is None:
            config = self._config
            self._session = _native._RemoteVision(
                config._vendor,
                config.model_dump_json(exclude={"api_key"}),
                config.api_key,
                self._transport is not None,
            )
            if self._transport is not None:
                self._http = host_client(self._transport, config)
        return self._session

    async def analyze_frame(
        self,
        frame: VideoFrame,
        *,
        prompt: str | None = None,
        response_schema: dict[str, Any] | None = None,
    ) -> VisionResult:
        _process.start()
        schema = None if response_schema is None else json.dumps(response_schema)
        with failing_as_roomkit():
            client = self._client()
            async with serving(None, self._label, self._http) as asks:
                pixels = (frame.data, frame.codec, frame.width, frame.height)
                text, metadata = await client.analyze(pixels, prompt, schema, asks)
        return VisionResult(description=text, metadata=json.loads(metadata))

    async def close(self) -> None:
        if _process.forked():
            return
        self._session = None
        http, self._http = self._http, None
        if http is not None:
            await http.aclose()
