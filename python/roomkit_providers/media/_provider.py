"""One asynchronous bridge for hosted media services."""

from __future__ import annotations

import json
from collections.abc import AsyncIterator, Sequence
from typing import ClassVar

from .. import _native, _process
from ..llm._failure import failing_as_roomkit
from . import VideoJob, VideoRequest
from ._config import Config


class Provider[C: Config]:
    """A client with independently resumable jobs and cancellable streams."""

    _config: ClassVar[type[Config]]

    def __init_subclass__(cls, *, config: type[Config]) -> None:
        super().__init_subclass__()
        cls._config = config

    def __init__(self, config: C) -> None:
        _process.enter()
        if not isinstance(config, self._config):
            raise TypeError("expected this media provider's configuration")
        _process.start()
        self._model: str = config.model_dump()["model"]
        self._client: _native._Media | None = _native._Media(
            config._vendor,
            config.model_dump_json(),
            getattr(config, config._key).get_secret_value(),
        )

    def _media(self) -> _native._Media:
        _process.enter()
        if self._client is None:
            raise RuntimeError("the media client is closed")
        return self._client

    async def create(self, request: VideoRequest) -> VideoJob:
        """Submit once. A connection failure can occur after the service accepts a job."""
        with failing_as_roomkit():
            return VideoJob.model_validate_json(
                await self._media().create(request.model_dump_json(exclude_none=True))
            )

    async def get(self, id: str) -> VideoJob:
        """Retrieve a job by its saved identifier."""
        with failing_as_roomkit():
            return VideoJob.model_validate_json(await self._media().get(id))

    async def wait(self, id: str, *, interval: float = 15, timeout_s: float = 1800) -> VideoJob:
        """Poll until completed or failed. Both times are in seconds."""
        with failing_as_roomkit():
            return VideoJob.model_validate_json(await self._media().wait(id, interval, timeout_s))

    async def download(self, id: str) -> bytes:
        """Retrieve a completed job's MP4."""
        with failing_as_roomkit():
            return await self._media().download(id)

    async def stream(
        self, prompt: str, media: Sequence[dict[str, str]], *, model: str | None = None
    ) -> AsyncIterator[str]:
        """Stream text deltas, preserving the model's media tokens verbatim."""
        output = self._media().stream(
            self._model if model is None else model, prompt, json.dumps(list(media))
        )
        try:
            while True:
                with failing_as_roomkit():
                    batch = await output.next()
                if batch is None:
                    return
                for delta in json.loads(batch):
                    yield delta
        finally:
            output.close()

    async def close(self) -> None:
        """Release the client. A remote job can still be retrieved by its id."""
        self._client = None
