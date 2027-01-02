"""SIP attachment lifetime, including handle reuse and asynchronous cancellation."""

from __future__ import annotations

import asyncio
from contextlib import AsyncExitStack
from unittest.mock import Mock

import pytest
from call_ports import LOCAL, udp_ports
from roomkit.voice import AudioChunk, VoiceSession
from roomkit_providers.voice import PT_G722, PT_PCMU, SIPRealtimeTransport, SIPVoiceBackend


def desk(signal: int, media: int, **options) -> SIPVoiceBackend:
    return SIPVoiceBackend(
        local_sip_addr=(LOCAL, signal),
        local_rtp_ip=LOCAL,
        rtp_port_start=media,
        rtp_port_end=media + 4,
        **options,
    )


@pytest.fixture
async def phones(request):
    rate = getattr(request.node, "callspec", None)
    codec = PT_G722 if rate and rate.params.get("rate") == 16000 else PT_PCMU
    src, dst, tx, rx = udp_ports(1, 1, 4, 4)
    phone = desk(src, tx)
    peer = desk(dst, rx)
    answered = asyncio.Queue()
    peer.on_call(answered.put_nowait)
    async with AsyncExitStack() as stack:
        for endpoint in [phone, peer]:
            stack.push_async_callback(endpoint.close)
            await endpoint.start()
        async with asyncio.timeout(3):
            call = await phone.dial(
                "sip:desk@localhost", "sip:caller@localhost", (LOCAL, dst), codec=codec
            )
            leg = await answered.get()
        yield phone, call, peer, leg


def session():
    return VoiceSession(id="agent", room_id="room", participant_id="alice", channel_id="voice")


async def test_realtime_accept_requires_original_live_call(phones):
    phone, call, _, leg = phones
    adapter = SIPRealtimeTransport(phone)
    other = session()
    other.id = call.id
    try:
        for wrong in [leg, other]:
            with pytest.raises(ValueError, match="live SIP call"):
                await adapter.accept(session(), wrong)
        active = session()
        await adapter.accept(active, call)
        with pytest.raises(ValueError, match="already bound"):
            await adapter.accept(session(), call)
        await adapter.disconnect(active)
        await adapter.accept(session(), call)
        await adapter.disconnect(active)
        assert phone.get_session(call.id) is call
    finally:
        await adapter.close()
    with pytest.raises(RuntimeError, match="closed"):
        await adapter.accept(session(), call)


async def test_realtime_audio_isolated_and_hangup_delivered_once(phones):
    phone, call, peer, leg = phones
    first, second = SIPRealtimeTransport(phone), SIPRealtimeTransport(phone)
    active = session()
    received, ended = asyncio.Queue(), asyncio.Queue()
    first.on_client_disconnected(ended.put_nowait)
    first.on_audio_received(lambda s, data: received.put_nowait((s, data)))
    unrelated = Mock()
    second.on_audio_received(unrelated)
    try:
        await first.accept(active, call)
        async with asyncio.timeout(3):
            await peer.send_audio(leg, b"\x01\x02" * 800)
            peer.end_of_response(leg)
            target, pcm = await received.get()
            assert target is active and len(pcm) == 320
            unrelated.assert_not_called()
            await second.close()
            assert phone.get_session(call.id) is call
            await peer.disconnect(leg)
            assert await ended.get() is active
            await first.send_audio(active, bytes(320))
            assert not first.is_playing(active)
            assert ended.empty()
    finally:
        await first.close()
        await second.close()


async def test_cancelled_sender_of_a_sip_stream_is_cancelled(phones):
    phone, call, _, _ = phones
    entered = asyncio.Event()

    async def chunks():
        yield AudioChunk(data=bytes(320), sample_rate=8000)
        entered.set()
        await asyncio.Future()

    task = asyncio.create_task(phone.send_audio(call, chunks()))
    await asyncio.wait_for(entered.wait(), 1)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task
    assert not phone.is_playing(call)


async def test_shared_close_finishes_once(phones):
    phone, call, _, _ = phones
    stopped = []
    phone.on_call_disconnected(stopped.append)
    await asyncio.gather(phone.close(), phone.close())
    assert stopped == [call]
    with pytest.raises(RuntimeError, match="closed"):
        await phone.start()
