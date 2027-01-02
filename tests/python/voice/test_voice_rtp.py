"""Standalone RTP streaming, application failures and cancellation."""

import asyncio
import socket
from contextlib import AsyncExitStack
from copy import copy

import pytest
from call_ports import LOCAL, udp_ports
from roomkit.voice import AudioChunk
from roomkit_providers.voice import RTPVoiceBackend


@pytest.fixture
async def line():
    tx, rx = udp_ports(2, 2)
    async with AsyncExitStack() as stack:
        wire = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        wire.setblocking(False)
        wire.bind((LOCAL, rx))
        phone = RTPVoiceBackend(local_addr=(LOCAL, tx), remote_addr=(LOCAL, rx))
        stack.push_async_callback(phone.close)
        call = await phone.connect("room", "user", "voice")
        yield phone, call, wire


async def test_stream_split_across_samples_and_padding(line):
    backend, call, wire = line

    async def chunks():
        yield AudioChunk(data=b"\x00", sample_rate=8000)
        yield AudioChunk(data=b"\x10\x00" * 160 + b"\x10", sample_rate=8000)

    async with asyncio.timeout(2):
        await backend.send_audio(call, chunks())
        receive = asyncio.get_running_loop().sock_recv
        first, second = await receive(wire, 1024), await receive(wire, 1024)
        assert len(first) == len(second) == 172
        assert first[12:] == second[12:13] * 160
        assert len(set(second[13:])) == 1 and second[13] != second[12]
        assert not backend.is_playing(call)


@pytest.mark.parametrize("action", ["interrupt", "disconnect", "close", "cancel"])
async def test_blocked_producer_and_teardown(line, action):
    backend, call, _ = line
    entered = asyncio.Event()
    done = asyncio.Event()

    async def chunks():
        try:
            yield AudioChunk(data=bytes(320), sample_rate=8000)
            entered.set()
            await asyncio.Future()
        finally:
            done.set()

    async with asyncio.timeout(2):
        work = asyncio.create_task(backend.send_audio(call, chunks()))
        await entered.wait()
        assert backend.is_playing(call)
        assert not await backend.cancel_audio(copy(call))
        if action == "cancel":
            work.cancel()
            with pytest.raises(asyncio.CancelledError):
                await work
        else:
            if action == "interrupt":
                assert await backend.cancel_audio(call)
            elif action == "disconnect":
                await backend.disconnect(call)
            else:
                await backend.close()
            await work
        assert done.is_set()
        assert not backend.is_playing(call)
        assert not await backend.cancel_audio(call)


async def test_failing_stream_reaches_caller(line):
    backend, call, _ = line

    async def chunks():
        yield AudioChunk(data=bytes(320), sample_rate=8000)
        raise RuntimeError("tts down")

    with pytest.raises(RuntimeError, match="tts down"):
        await backend.send_audio(call, chunks())
    assert not backend.is_playing(call)


async def test_transport_failure_is_absorbed(line, monkeypatch, caplog):
    backend, call, _ = line

    def fail(_):
        raise OSError("socket gone")

    async def chunks():
        yield AudioChunk(data=bytes(320), sample_rate=8000)

    monkeypatch.setattr(backend._calls.find(call), "send_pcm", fail)
    await backend.send_audio(call, chunks())
    assert "socket gone" in caplog.text
