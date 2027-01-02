"""Exercise outgoing call metadata and terminal errors on the wire."""

import asyncio
import socket

import pytest
from call_ports import LOCAL, udp_ports
from roomkit_providers.voice import PT_G722, PT_PCMA, PT_PCMU
from test_sip import pair
from test_voice_session_lifecycle import desk


@pytest.mark.parametrize(("pt", "rate"), [(PT_PCMU, 8000), (PT_PCMA, 8000), (PT_G722, 16000)])
async def test_dial_negotiation_callbacks_and_transfer_refusal(pt, rate):
    async with pair() as (phone, peer, dial):
        ready, ended, traces = [], [], []
        phone.on_call(ready.append)
        phone.on_call_disconnected(ended.append)
        phone.set_trace_emitter(traces.append)
        call, leg = await dial(codec=pt)
        assert ready == [call]
        assert call.metadata["direction"] == "outbound"
        assert call.id == call.metadata["call_id"] == leg.id == call.room_id
        assert leg.room_id == call.room_id
        for backend, session in ((phone, call), (peer, leg)):
            assert backend.get_codec_rate(session.id) == rate
            assert session.metadata["payload_type"] == pt
            for key in ("input_sample_rate", "output_sample_rate", "codec_sample_rate"):
                assert session.metadata[key] == rate
        await phone.disconnect(call, cause=16, text="Done")
        assert ended == ready
        assert [t.summary for t in traces] == ["INVITE", "200 OK", "BYE"]
        assert all(not t.raw for t in traces)
        with pytest.raises(RuntimeError, match="active"):
            await phone.blind_transfer(call, "sip:other@localhost")


async def test_setup_failures_do_not_publish_or_consume_media_slots():
    src, dst, media = udp_ports(1, 1, 2)
    caller = desk(src, media, max_sessions=1)
    ready = []
    caller.on_call(ready.append)
    args = ("sip:desk@localhost", "sip:caller@localhost", (LOCAL, dst))
    with pytest.raises(RuntimeError, match="start"):
        await caller.dial(*args)
    await caller.start()
    try:
        with pytest.raises(ValueError, match="Unsupported codec"):
            await caller.dial(*args, codec=95)
        for headers in [{"From": "spoof"}, {"X-Name": "value\r\nMore: values"}]:
            with pytest.raises(RuntimeError, match="header"):
                await caller.dial(*args, extra_headers=headers)
        assert not ready
    finally:
        await caller.close()


@pytest.mark.parametrize("cancel", [False, True])
async def test_no_answer_and_cancel_release_the_call(cancel):
    src, dst, media = udp_ports(1, 1, 4)
    caller = desk(src, media, max_sessions=1)
    ready = []
    caller.on_call(ready.append)
    loop = asyncio.get_running_loop()
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
        peer.bind((LOCAL, dst))
        peer.setblocking(False)
        await caller.start()
        try:
            async with asyncio.timeout(4):
                task = asyncio.create_task(
                    caller.dial(
                        "sip:desk@localhost",
                        "sip:caller@localhost",
                        (LOCAL, dst),
                        timeout=2 if cancel else 0.2,
                    )
                )
                assert (await loop.sock_recv(peer, 8192)).startswith(b"INVITE ")
                if cancel:
                    task.cancel()
                with pytest.raises(asyncio.CancelledError if cancel else TimeoutError):
                    await task
                assert (await loop.sock_recv(peer, 8192)).startswith(b"CANCEL ")
                assert not ready
        finally:
            await caller.close()
