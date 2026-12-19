"""Forward one authorized RoomKit audio track to an HTTP audio/L16 receiver."""

from __future__ import annotations

from typing import TYPE_CHECKING

from . import _native, _process
from .llm._failure import failing_as_roomkit

if TYPE_CHECKING:
    from roomkit.voice import AudioFrame

__all__ = ["AudioTelemetry"]


class AudioTelemetry:
    """A passive PCM sink for one continuous track at a fixed sample rate.

    Use a separate instance for each source and direction. The endpoint is
    the full upload URL. Only the source and track labels and starting offset
    are sent alongside the audio. Give these opaque names without personal data.
    """

    def __init__(
        self, endpoint: str, source: str, track: str, sample_rate: int, offset_ms: int = 0
    ) -> None:
        _process.start()
        self._track = _native._AudioTelemetry(endpoint, source, track, sample_rate, offset_ms)

    def push_frame(self, frame: AudioFrame) -> bool:
        """Queue signed PCM. The worker converts mono or stereo to mono PCM16."""
        _process.enter()
        return self._track.push(frame.data, frame.sample_rate, frame.channels, frame.sample_width)

    def push_pcm(self, data: bytes, sample_rate: int) -> bool:
        """Queue little-endian mono PCM16. False means the track stopped."""
        _process.enter()
        return self._track.push(data, sample_rate, 1, 2)

    async def close(self) -> None:
        """Finish uploading and report any format, queue or transport failure."""
        _process.enter()
        with failing_as_roomkit():
            await self._track.close()
