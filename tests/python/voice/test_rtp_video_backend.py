"""Exercise both sides of a combined RTP call using real UDP sockets."""

from __future__ import annotations

import asyncio
import socket
from collections.abc import AsyncIterator
from contextlib import AsyncExitStack

import pytest
from call_ports import LOCAL, udp_ports
from roomkit.video import AudioVideoBackend, VideoChunk, VideoFrame, VideoSessionState
from roomkit.voice import AudioChunk, VoiceSessionState
from roomkit_providers.voice import RTPVideoBackend


def endpoint(audio: int, video: int, remote_audio: int, remote_video: int) -> RTPVideoBackend:
    return RTPVideoBackend(
        local_addr=(LOCAL, audio),
        video_local_addr=(LOCAL, video),
        remote_addr=(LOCAL, remote_audio),
        video_remote_addr=(LOCAL, remote_video),
    )


@pytest.mark.parametrize("end", ["audio", "video", "close"])
async def test_call_lifecycle(end: str) -> None:
    audio, video = udp_ports(2, 2)
    backend = endpoint(0, 0, audio, video)
    assert isinstance(backend, AudioVideoBackend)
    assert backend.name == "RTP-AV"
    ready, tracks, ended, gone = [], [], [], []
    backend.on_session_ready(ready.append)
    backend.video.on_session_ready(tracks.append)
    backend.on_client_disconnected(ended.append)
    backend.video.on_client_disconnected(gone.append)
    try:
        with pytest.raises(NotImplementedError):
            await backend.video.connect("room", "caller", "av")
        first = await backend.connect("room", "caller", "av", metadata={"custom": object()})
        second = await backend.connect("other", "speaker", "av")
        assert ready == [first, second]
        assert "custom" in first.metadata
        assert first.id != second.id
        track = backend.video.get_session(first.id)
        assert track and tracks == [track, backend.video.get_session(second.id)]
        assert backend.video.list_sessions("room") == [track]
        if end == "audio":
            await backend.disconnect(first)
        elif end == "video":
            await backend.video.disconnect(track)
        if end != "close":
            assert ended == [first] and gone == [track]
            assert backend.get_session(second.id) is second
        await backend.close()
        assert first.state == VoiceSessionState.ENDED and track.state == VideoSessionState.ENDED
        assert backend.get_session(first.id) is backend.video.get_session(first.id) is None
        assert len(ended) == len(gone) == 2
        await backend.video.send_video(track, b"\x65")
    finally:
        await backend.close()
    assert len(ended) == len(gone) == 2


async def test_per_call_destinations_and_failed_setup_release_both_pairs() -> None:
    audio, video, rx, rv = udp_ports(2, 2, 2, 2)
    backend = RTPVideoBackend(local_addr=(LOCAL, audio), video_local_addr=(LOCAL, video))
    targets = {"remote_addr": (LOCAL, rx), "video_remote_addr": (LOCAL, rv)}
    try:
        for key in targets:
            with pytest.raises(ValueError, match=key):
                await backend.connect(
                    "room", "caller", "av", metadata={k: v for k, v in targets.items() if k != key}
                )
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as busy:
            busy.bind((LOCAL, video + 1))
            with pytest.raises(Exception, match="(?i)address|bind|port"):
                await backend.connect("room", "caller", "av", metadata=targets)
        assert backend.list_sessions("room") == backend.video.list_sessions("room") == []
        call = await backend.connect("room", "caller", "av", metadata=targets)
        assert call.metadata["remote_addr"] == targets["remote_addr"]
        assert (
            backend.video.get_session(call.id).metadata["video_remote_addr"]
            == targets["video_remote_addr"]
        )
    finally:
        await backend.close()


@pytest.mark.parametrize("primary", [True, False])
async def test_audio_dtmf_fragmented_video_and_taps(primary: bool) -> None:
    a, v, b, w = udp_ports(2, 2, 2, 2)
    left, right = endpoint(a, v, b, w), endpoint(b, w, a, v)
    audio, digits, frames = asyncio.Queue(), asyncio.Queue(), asyncio.Queue()
    second_tap, main = [], []
    right.on_audio_received(lambda session, frame: audio.put_nowait((session, frame)))
    right.on_dtmf_received(lambda session, event: digits.put_nowait((session, event.digit)))
    right.video.add_video_tap(lambda session, frame: frames.put_nowait((session, frame)))
    right.video.add_video_tap(lambda _, frame: second_tap.append(frame))
    if primary:
        right.video.on_video_received(lambda _, frame: main.append(frame))
    async with AsyncExitStack() as stack, asyncio.timeout(4):
        for backend in (left, right):
            stack.push_async_callback(backend.close)
        sender = await left.connect("room", "from", "av")
        receiver = await right.connect("room", "to", "av")
        for _ in range(9):
            left.send_audio_sync(sender, AudioChunk(data=b"\x00\x10" * 160))
        owner, pcm = await audio.get()
        assert owner is receiver and pcm.sample_rate == 8000 and any(pcm.data)
        left.send_dtmf(sender, "7")
        assert await digits.get() == (receiver, "7")
        out = left.video.get_session(sender.id)
        incoming = right.video.get_session(receiver.id)
        nal = b"\x65" + b"a" * 3600
        await left.video.send_video(out, nal)
        track, first = await frames.get()
        assert track is incoming and first.keyframe and first.data.endswith(nal)

        async def stream() -> AsyncIterator[VideoChunk]:
            yield VideoChunk(data=b"\x61abc", timestamp_ms=100)
            raise LookupError("upstream")

        with pytest.raises(LookupError, match="upstream"):
            await left.video.send_video(out, stream())
        _, second = await frames.get()
        assert second.sequence == first.sequence + 1 and second.data.endswith(b"\x61abc")
        assert second_tap == [first, second]
        assert main == ([first, second] if primary else [])


async def test_one_annex_b_access_unit_one_timestamp_and_one_final_marker() -> None:
    audio, video = udp_ports(2, 2)
    peer = endpoint(0, 0, audio, video)
    async with AsyncExitStack() as stack, asyncio.timeout(3):
        stack.push_async_callback(peer.close)
        sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        sock.bind((LOCAL, video))
        sock.setblocking(False)
        call = await peer.connect("room", "caller", "av")
        track = peer.video.get_session(call.id)
        frame = VideoFrame(
            data=b"\x00\x00\x00\x01\x67abc\x00\x00\x01\x65def",
            keyframe=True,
            timestamp_ms=50_000_000,
        )
        peer.video.send_video_sync(track, frame)
        packets = [await asyncio.get_running_loop().sock_recv(sock, 2048) for _ in range(2)]
        assert [p[12:] for p in packets] == [b"\x67abc", b"\x65def"]
        assert [bool(p[1] & 128) for p in packets] == [False, True]
        assert all(int.from_bytes(p[4:8], "big") == 50_000_000 * 90 % (2**32) for p in packets)


async def test_shared_allocator_reserves_each_pair_and_rolls_back_exhaustion() -> None:
    rtp = pytest.importorskip("aiortp")
    base, rx, rv = udp_ports(4, 2, 2)
    ports = rtp.PortAllocator((base, base + 4))
    backend = RTPVideoBackend(
        local_addr=(LOCAL, 0),
        video_local_addr=(LOCAL, 0),
        remote_addr=(LOCAL, rx),
        video_remote_addr=(LOCAL, rv),
        port_allocator=ports,
        video_port_allocator=ports,
    )
    try:
        first, _ = await ports.allocate()
        with pytest.raises(RuntimeError, match="No available"):
            await backend.connect("room", "peer", "av")
        await ports.release(first)
        call = await backend.connect("room", "peer", "av")
        with pytest.raises(RuntimeError, match="No available"):
            await ports.allocate()
        await backend.disconnect(call)
        await backend.connect("room", "peer", "av")
    finally:
        await backend.close()
    for _ in range(2):
        await ports.allocate()


async def test_room_leave_ends_both_legs_once() -> None:
    from roomkit import AudioVideoChannel, RoomKit

    backend = endpoint(0, 0, *udp_ports(2, 2))
    calls, tracks = [], []
    backend.on_client_disconnected(calls.append)
    backend.video.on_client_disconnected(tracks.append)
    kit = RoomKit()
    try:
        kit.register_channel(AudioVideoChannel("phone", backend=backend))
        await kit.create_room(room_id="room")
        await kit.attach_channel("room", "phone")
        call = await kit.join("room", "phone", participant_id="alice")
        track = backend.video.get_session(call.id)
        assert track is not None and track.room_id == call.room_id == "room"
        await kit.leave(call)
        assert call.state == VoiceSessionState.ENDED
        assert track.state == VideoSessionState.ENDED
        assert backend.get_session(call.id) is backend.video.get_session(call.id) is None
    finally:
        await kit.close()
    assert calls == [call] and tracks == [track]
