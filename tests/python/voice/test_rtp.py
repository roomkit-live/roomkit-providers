"""Public RTP contract on native socket pairs, without a signaling layer."""

import asyncio
from contextlib import AsyncExitStack
from copy import copy
from unittest.mock import AsyncMock

import pytest
from call_ports import LOCAL, udp_ports
from roomkit.voice import AudioChunk, VoiceCapability, VoiceSessionState
from roomkit_providers.voice import RTPVoiceBackend


async def test_session_metadata_ownership_and_callbacks():
    source, a, b = udp_ports(4, 2, 2)
    desk = RTPVoiceBackend(local_addr=(LOCAL, 0), port_allocator=(source, source + 4))
    assert desk.name == "RTP"
    assert desk.capabilities & VoiceCapability.DTMF_SIGNALING
    assert desk.capabilities & VoiceCapability.INTERRUPTION
    ready = []
    desk.on_session_ready(ready.append)
    with pytest.raises(ValueError, match="remote_addr"):
        await desk.connect("one", "p", "voice")
    extra = {"remote_addr": (LOCAL, a), "custom": object()}
    try:
        first = await desk.connect("one", "p", "voice", metadata=extra)
        second = await desk.connect("two", "q", "voice", metadata={"remote_addr": (LOCAL, b)})
        assert first.id != second.id
        assert first.metadata["custom"] is extra["custom"]
        assert extra["remote_addr"] == first.metadata["remote_addr"] == (LOCAL, a)
        assert ready == [first, second]
        assert desk.list_sessions("one") == [first]
        assert desk.get_session(second.id) is second
        await desk.disconnect(copy(first))
        assert first.state == VoiceSessionState.ACTIVE
        await desk.disconnect(first)
        assert desk.get_session(first.id) is None
        assert first.state == VoiceSessionState.ENDED
        await desk.disconnect(first)
    finally:
        await desk.close()
    assert second.state == VoiceSessionState.ENDED
    assert not desk.list_sessions("two")
    await desk.close()


@pytest.mark.parametrize("valid", [True, False])
async def test_application_port_lease_released_exactly_once(valid):
    port, remote = udp_ports(2, 2)
    allocator = AsyncMock()
    allocator.allocate.return_value = (port, port + int(valid))
    backend = RTPVoiceBackend(
        local_addr=(LOCAL, 0), remote_addr=(LOCAL, remote), port_allocator=allocator
    )
    try:
        if valid:
            call = await backend.connect("room", "user", "voice")
            allocator.release.assert_not_called()
            await backend.disconnect(call)
        else:
            with pytest.raises(ValueError, match="adjacent"):
                await backend.connect("room", "user", "voice")
    finally:
        await backend.close()
    allocator.release.assert_awaited_once_with(port)


@pytest.mark.parametrize(("payload", "rate"), [(0, 8000), (8, 8000), (9, 16000), (11, 16000)])
async def test_pcm_and_repeated_keys_across_native_endpoints(payload, rate):
    a, b = udp_ports(2, 2)
    async with AsyncExitStack() as stack, asyncio.timeout(4):
        calls = []
        for src, dst in ((a, b), (b, a)):
            phone = RTPVoiceBackend(
                local_addr=(LOCAL, src),
                remote_addr=(LOCAL, dst),
                payload_type=payload,
                clock_rate=8000 if payload == 9 else rate,
            )
            stack.push_async_callback(phone.close)
            calls.append((phone, await phone.connect("room", "p", "voice")))
        (sender, call), (receiver, other) = calls
        pcm, keys = asyncio.Queue(), asyncio.Queue()
        seen = []
        receiver.on_audio_received(lambda s, f: pcm.put_nowait((s, f)))
        receiver.on_dtmf_received(lambda s, event: keys.put_nowait((s, event)))
        receiver.on_dtmf_received(lambda s, event: seen.append(event.digit))
        sender.send_audio_sync(call, AudioChunk(data=b"\x00\x10" * (rate // 5), sample_rate=rate))
        owner, frame = await pcm.get()
        assert owner is other and frame.sample_rate == rate
        assert frame.sample_width == 2 and frame.channels == 1 and any(frame.data)
        for digit in ("1", "1", "#"):
            sender.send_dtmf(call, digit)
            owner, event = await keys.get()
            assert owner is other and event.digit == digit and event.duration_ms == 160
        assert seen == ["1", "1", "#"]
