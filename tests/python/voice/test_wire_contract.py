"""The optional transports keep the SDK media format and cleanup rules."""

import asyncio
import struct

import pytest
from roomkit.video import AudioVideoBackend
from roomkit.voice import VoiceBackend
from roomkit.voice._g711 import mulaw_to_pcm16, pcm16_to_mulaw
from roomkit.voice._limits import MAX_INBOUND_AUDIO_FRAME_BYTES
from roomkit_providers.voice import (
    RTPVideoBackend,
    RTPVoiceBackend,
    SIPRealtimeTransport,
    SIPVideoBackend,
    SIPVoiceBackend,
    TwilioWebSocketBackend,
    WebTransportBackend,
    _g711,
    _limits,
)
from roomkit_providers.voice._support import cancel_and_wait


def test_shared_call_types() -> None:
    assert issubclass(SIPVideoBackend, SIPVoiceBackend)
    assert issubclass(RTPVideoBackend, RTPVoiceBackend)
    for backend in (SIPVideoBackend, RTPVideoBackend):
        assert issubclass(backend, AudioVideoBackend)
    for backend in (SIPRealtimeTransport, TwilioWebSocketBackend, WebTransportBackend):
        assert issubclass(backend, VoiceBackend)


def test_twilio_matches_the_sdk_for_every_sample_and_code() -> None:
    pcm = struct.pack("<65536h", *range(-32768, 32768))
    codes = bytes(range(256))
    assert _g711.pcm16_to_mulaw(pcm) == pcm16_to_mulaw(pcm)
    assert _g711.mulaw_to_pcm16(codes) == mulaw_to_pcm16(codes)
    assert _limits.MAX_INBOUND_AUDIO_FRAME_BYTES == MAX_INBOUND_AUDIO_FRAME_BYTES


async def test_close_finishes_worker_cleanup_before_propagating_cancellation() -> None:
    started = asyncio.Event()
    closing = asyncio.Event()
    release = asyncio.Event()

    async def worker() -> None:
        started.set()
        try:
            await asyncio.Future()
        finally:
            closing.set()
            await release.wait()

    async with asyncio.timeout(2):
        task = asyncio.create_task(worker())
        await started.wait()
        close = asyncio.create_task(cancel_and_wait(task, task, None))
        await closing.wait()
        close.cancel()
        await asyncio.sleep(0)
        assert not close.done()
        release.set()
        with pytest.raises(asyncio.CancelledError):
            await close
        assert task.cancelled()
