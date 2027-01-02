"""Observe RTP timestamps on the wire, independent of the Python pacer."""

import asyncio
import struct
from contextlib import AsyncExitStack

import pytest
from call_ports import LOCAL, udp_ports
from roomkit.voice import AudioChunk
from test_sip_video_backend import final, invite, sip, udp
from test_voice_session_lifecycle import desk


async def line(stack, **options):
    dst, src, a, v, pool = udp_ports(1, 1, 2, 2, 4)
    phone = desk(dst, pool, **options)
    ready = asyncio.Queue()
    phone.on_call(ready.put_nowait)
    sock = udp(stack, src)
    audio = udp(stack, a)
    await phone.start()
    stack.push_async_callback(phone.close)
    offer = invite(src, a, v)
    sock.sendto(offer, (LOCAL, dst))
    reply = await final(sock)
    assert reply.status_code == 200
    msg = sip.SipMessage.parse(offer)
    ack = [
        "ACK sip:desk@localhost SIP/2.0",
        f"Via: {msg.get_header('Via')}",
        f"From: {msg.get_header('From')}",
        f"To: {reply.get_header('To')}",
        f"Call-ID: {msg.get_header('Call-ID')}",
        "CSeq: 1 ACK",
        "Max-Forwards: 70",
        "Content-Length: 0",
        "",
        "",
    ]
    sock.sendto("\r\n".join(ack).encode(), (LOCAL, dst))
    return phone, await ready.get(), audio


@pytest.mark.parametrize("count", [1, 10])
async def test_burst_and_uncovered_idle_time(count):
    async with asyncio.timeout(4), AsyncExitStack() as stack:
        phone, call, wire = await line(stack)
        loop = asyncio.get_running_loop()

        async def receive():
            packet = await loop.sock_recv(wire, 2048)
            assert len(packet) == 172
            return int.from_bytes(packet[4:8], "big")

        def send(samples):
            phone.send_audio_sync(call, AudioChunk(data=bytes(samples * 2), sample_rate=8000))

        start = loop.time()
        send(160 * count)
        initial = await receive()
        for offset in range(1, count):
            assert (await receive() - initial) % 2**32 == offset * 160
        send(80)
        with pytest.raises(TimeoutError):
            await asyncio.wait_for(receive(), 0.04)
        await asyncio.sleep(0.34)
        send(80)
        elapsed = loop.time() - start
        assert (await receive() - initial) % 2**32 == pytest.approx(elapsed * 8000, abs=240)


@pytest.mark.parametrize("plc", [False, True])
async def test_confirmed_loss_and_replacement_frames_are_per_call(plc):
    async with asyncio.timeout(4), AsyncExitStack() as stack:
        phone, call, wire = await line(stack, plc=plc)
        received = asyncio.Queue()
        phone.subscribe_audio_received(lambda _, frame: received.put_nowait(frame.data))
        phone.send_audio_sync(call, AudioChunk(data=bytes(320), sample_rate=8000))
        _, peer = await asyncio.get_running_loop().sock_recvfrom(wire, 2048)
        assert call.metadata["packets_lost"] == call.metadata["concealed_frames"] == 0
        # Sequence 2 carries comfort noise. Only slots 4 and 5 are missing.
        for seq in (1, 2, 3, 6, 7, 8, 9, 10):
            pt, data = (13, bytes([40])) if seq == 2 else (0, bytes([32]) * 160)
            wire.sendto(struct.pack("!BBHII", 128, pt, seq, 160 * seq, 1234) + data, peer)
        pcm = [await received.get() for _ in range(6 + 2 * int(plc))]
        assert all(len(frame) == 320 for frame in pcm)
        assert call.metadata["packets_lost"] == 2
        assert call.metadata["concealed_frames"] == (2 if plc else 0)
        await phone.disconnect(call)
        assert call.metadata["packets_lost"] == 2
        assert call.metadata["concealed_frames"] == (2 if plc else 0)
