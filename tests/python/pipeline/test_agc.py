"""Exercise the native adaptive gain controller through RoomKit's frame API."""

from dataclasses import replace

import pytest
from roomkit.voice import AudioFrame
from roomkit.voice.pipeline.agc import AGCProvider
from roomkit.voice.pipeline.config import AudioPipelineConfig
from roomkit_providers.pipeline.agc import WebRTCAGCProvider


@pytest.mark.parametrize("rate", [8000, 16000, 32000, 44100, 48000])
@pytest.mark.parametrize("channels", [1, 2])
def test_gain_preserves_pcm_layout_and_annotations(rate: int, channels: int) -> None:
    controller = WebRTCAGCProvider()
    assert isinstance(controller, AGCProvider)
    config = AudioPipelineConfig(agc=controller)
    assert config.agc is controller
    assert controller.name == "webrtc_agc2"
    marker = object()
    frame = AudioFrame(
        data=bytes(2 * channels * (rate // 100 + 5)),
        sample_rate=rate,
        channels=channels,
        timestamp_ms=30.5,
        metadata={"marker": marker},
    )
    result = controller.process(frame, "left")
    assert result == replace(frame, metadata={"marker": marker, "gain_applied_db": 0.0})
    assert frame.metadata == {"marker": marker}
    controller.close()


def test_gain_reset_and_stream_isolation() -> None:
    controller = WebRTCAGCProvider()
    frame = AudioFrame(data=b"\x00\x02" * 160, sample_rate=16000)
    first = controller.process(frame, "mic")
    assert first.data != frame.data
    for _ in range(15):
        controller.process(frame, "mic")
    assert controller.process(frame, "guest") == first
    controller.reset("mic")
    assert controller.process(frame, "mic") == first
    controller.close()
    controller.close()
    assert controller.process(frame, "guest") == frame


def test_invalid_pcm_resets_only_the_affected_stream() -> None:
    controller = WebRTCAGCProvider()
    frame = AudioFrame(data=b"\x00\x02" * 160, sample_rate=16000)
    first = controller.process(frame, "mic")
    assert controller.process(frame, "guest") == first
    with pytest.raises(ValueError, match="PCM16"):
        controller.process(replace(frame, sample_width=4), "mic")
    assert controller.process(frame, "mic") == first
    assert controller.process(frame, "guest") != first
    controller.close()
