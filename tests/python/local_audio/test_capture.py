"""Exercise the public shared microphone path without an installed audio driver."""

import asyncio
import sys
from types import SimpleNamespace
from unittest.mock import Mock

import pytest
from fake_audio_devices import FakeMic
from roomkit_providers.local_audio import LocalAudioBackend, LocalMicSource


@pytest.mark.parametrize("component", [LocalMicSource, LocalAudioBackend])
def test_missing_device_package_names_the_extra(monkeypatch, component):
    monkeypatch.setitem(sys.modules, "sounddevice", None)
    with pytest.raises(ImportError, match=r"roomkit-providers\[local-audio\]"):
        component()


async def test_one_microphone_replays_and_keeps_capturing_after_disconnect(monkeypatch):
    mic = FakeMic()
    open_device = Mock(return_value=mic)
    monkeypatch.setitem(sys.modules, "sounddevice", SimpleNamespace(RawInputStream=open_device))
    source = LocalMicSource(input_device="headset")
    backend = LocalAudioBackend(source=source, mute_mic_during_playback=False)
    loop = asyncio.get_running_loop()
    observed = asyncio.Queue()
    delivered = asyncio.Queue()
    sub = source.subscribe(lambda frame: loop.call_soon_threadsafe(observed.put_nowait, frame))
    backend.on_audio_received(lambda _, frame: delivered.put_nowait(frame))
    mark = source.mark()
    source.start()
    try:
        source.start()
        open_device.assert_called_once()
        assert open_device.call_args.kwargs["device"] == "headset"
        assert source.input_latency_ms == 20
        mic.held.extend(b"\x02\x00" * 320)
        first = await asyncio.wait_for(observed.get(), 2)
        session = await backend.connect("room", "user", "voice", metadata={"capture_since": mark})
        await backend.start_listening(session)
        assert (await asyncio.wait_for(delivered.get(), 2)).data == first.data
        mic.held.extend(b"\x03\x00" * 320)
        second = await asyncio.wait_for(observed.get(), 2)
        assert (await asyncio.wait_for(delivered.get(), 2)).data == second.data != first.data
        await backend.disconnect(session)
        mic.held.extend(first.data)
        assert (await asyncio.wait_for(observed.get(), 2)).data == first.data
        assert delivered.empty()
        open_device.assert_called_once()
    finally:
        sub.unsubscribe()
        source.stop()
        source.stop()
        await backend.close()
    assert source.input_latency_ms is None
    assert mic.calls == ["start", "abort", "close"]
