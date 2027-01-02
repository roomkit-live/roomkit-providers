"""Public playback options and application callbacks on native SIP calls."""

import asyncio

import pytest
from roomkit.voice import AudioChunk
from test_sip import pair


@pytest.mark.parametrize("fill", [False, True])
async def test_callbacks_and_buffered_playback(fill):
    async with pair(
        pacer_prebuffer_ms=20, pacer_jitter_headroom_ms=10, outbound_silence_fill=fill
    ) as (caller, peer, dial):
        frames = []
        unsubscribe = peer.on_audio_played(lambda s, f: frames.append(f))
        first, second = asyncio.Event(), asyncio.Event()
        caller.on_audio_received(lambda *_: first.set())
        off = caller.subscribe_audio_received(lambda *_: second.set())
        _, leg = await dial()

        async def chunks():
            for _ in range(5):
                yield AudioChunk(data=b"\x10\x01" * 160, sample_rate=8000)

        await peer.send_audio(leg, chunks())
        await first.wait()
        await second.wait()
        off()
        assert await peer.wait_playback(leg)
        assert sum(frame.metadata["played_bytes"] for frame in frames) == 1600
        assert any(frame.metadata["playback_ended"] for frame in frames)
        unsubscribe()
        count = len(frames)
        await peer.send_audio(leg, bytes(320))
        assert await peer.cancel_audio(leg)
        assert not peer.is_playing(leg)
        assert len(frames) == count
