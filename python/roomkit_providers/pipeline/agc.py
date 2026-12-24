"""WebRTC adaptive digital gain for the RoomKit audio pipeline."""

from dataclasses import replace

from roomkit.voice import AudioFrame
from roomkit.voice.pipeline.agc import AGCProvider

from roomkit_providers._native import _GainController

__all__ = ["WebRTCAGCProvider"]


class WebRTCAGCProvider(AGCProvider):
    """WebRTC AGC2 and peak limiter with independent state per input stream."""

    def __init__(self) -> None:
        self._controller = _GainController()

    @property
    def name(self) -> str:
        return "webrtc_agc2"

    def process(self, frame: AudioFrame, stream: str) -> AudioFrame:
        """Apply gain to PCM16 while preserving frame size and application metadata."""
        data, gain = self._controller.process(
            frame.data, frame.sample_rate, frame.channels, frame.sample_width, stream
        )
        metadata = frame.metadata.copy()
        if gain is not None:
            metadata["gain_applied_db"] = gain
        return replace(frame, data=data, metadata=metadata)

    def reset(self, stream: str) -> None:
        """Discard one input's gain history."""
        self._controller.reset(stream)

    def close(self) -> None:
        """Release all stream state. Subsequent valid frames pass through."""
        self._controller.close()
