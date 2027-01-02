"""SIP admission, audio options and call-owned video on loopback."""

from __future__ import annotations

import asyncio
import secrets
import socket
from contextlib import AsyncExitStack
from copy import copy
from typing import Any

import pytest
from call_ports import LOCAL, udp_ports
from roomkit.voice import AudioChunk
from roomkit_providers.voice import SIPVideoBackend

sip = pytest.importorskip("aiosipua")


def phone(port: int, media: int, slots: int = 4, **kwargs: Any) -> SIPVideoBackend:
    return SIPVideoBackend(
        local_sip_addr=(LOCAL, port),
        local_rtp_ip=LOCAL,
        rtp_port_start=media,
        rtp_port_end=media + slots,
        **kwargs,
    )


async def start(stack: AsyncExitStack, desk: SIPVideoBackend) -> None:
    stack.push_async_callback(desk.close)
    await desk.start()


def udp(stack: AsyncExitStack, port: int) -> socket.socket:
    sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
    sock.bind((LOCAL, port))
    sock.setblocking(False)
    return sock


def invite(src: int, audio: int, video: int, host: str = LOCAL) -> bytes:
    sdp = sip.build_sdp(host, audio, 0, "PCMU")
    sdp.media.append(sip.build_video_sdp(host, video).video)
    body = sip.serialize_sdp(sdp)
    return (
        "INVITE sip:desk@localhost SIP/2.0\r\n"
        f"Via: SIP/2.0/UDP {LOCAL}:{src};branch=z9hG4bK{secrets.token_hex(8)};rport\r\n"
        "From: <sip:caller@localhost>;tag=one\r\nTo: <sip:desk@localhost>\r\n"
        f"Call-ID: {secrets.token_hex(10)}\r\nCSeq: 1 INVITE\r\n"
        f"Max-Forwards: 70\r\nContact: <sip:caller@{LOCAL}:{src}>\r\n"
        f"Content-Type: application/sdp\r\nContent-Length: {len(body)}\r\n\r\n{body}"
    ).encode()


async def final(sock: socket.socket) -> Any:
    while True:
        packet = await asyncio.get_running_loop().sock_recv(sock, 8192)
        response = sip.SipMessage.parse(packet)
        if response.status_code >= 200:
            return response


def test_never_implicitly_relatch_media() -> None:
    with pytest.raises(ValueError, match="symmetric_rtp.*trusted_media_ips"):
        SIPVideoBackend(symmetric_rtp=True)


@pytest.mark.parametrize("kind", ["deny", "error", "challenge", "busy", "invalid"])
async def test_refusal_never_publishes_either_leg(kind: str) -> None:
    src, dst, a, v, media = udp_ports(1, 1, 2, 2, 4)
    peer = phone(
        dst, media, auth_users={"test": secrets.token_hex(12)} if kind == "challenge" else None
    )
    ready, tracks, filtered = [], [], []
    peer.on_session_ready(ready.append)
    peer.video.on_session_ready(tracks.append)

    def check(call):
        filtered.append(call)
        if kind == "error":
            raise RuntimeError("routing unavailable")
        if kind == "deny":
            return (486, "Busy Here")
        if kind == "invalid":
            return (200, "OK")
        return None

    peer.set_invite_filter(check)
    async with AsyncExitStack() as stack, asyncio.timeout(4):
        sock = udp(stack, src)
        if kind == "busy":
            udp(stack, media)
            udp(stack, media + 2)
        await start(stack, peer)
        sock.sendto(invite(src, a, v), (LOCAL, dst))
        status = (await final(sock)).status_code
        assert (
            status
            == {"error": 500, "invalid": 500, "deny": 486, "busy": 503, "challenge": 401}[kind]
        )
        assert len(filtered) == (0 if kind == "challenge" else 1)
        assert not ready and not tracks


async def test_pending_filter_retransmission_cancel_and_other_caller() -> None:
    src, other, dst, a, v, media = udp_ports(1, 1, 1, 2, 2, 4)
    peer = phone(dst, media)
    entered, release = asyncio.Event(), asyncio.Event()
    seen, ready = [], []

    async def check(call):
        seen.append(call.source_addr)
        if call.source_addr[1] == src:
            entered.set()
            await release.wait()
            return None
        return (403, "Forbidden")

    peer.set_invite_filter(check)
    peer.on_session_ready(ready.append)
    async with AsyncExitStack() as stack, asyncio.timeout(4):
        sock, second = udp(stack, src), udp(stack, other)
        await start(stack, peer)
        target = (LOCAL, dst)
        wire = invite(src, a, v)
        sock.sendto(wire, target)
        await entered.wait()
        trying = await asyncio.get_running_loop().sock_recv(sock, 8192)
        assert sip.SipMessage.parse(trying).status_code == 100
        sock.sendto(wire, target)
        second.sendto(invite(other, a, v), target)
        assert (await final(second)).status_code == 403
        cancel = (
            wire.split(b"Content-Type:")[0].replace(b"INVITE", b"CANCEL")
            + b"Content-Length: 0\r\n\r\n"
        )
        sock.sendto(cancel, target)
        assert (await final(sock)).status_code == 200
        assert (await final(sock)).status_code == 487
        release.set()
        sock.sendto(wire, target)
        assert (await final(sock)).status_code == 487
        assert seen == [(LOCAL, src), (LOCAL, other)]
        assert not ready


@pytest.mark.parametrize("lookup", ["resolver", "static"])
async def test_digest_then_async_filter_audio_only_and_clocked_playout(lookup: str) -> None:
    src, dst, a, b = udp_ports(1, 1, 2, 2)
    password = secrets.token_hex(12)
    caller = phone(src, a, 2)
    desk = phone(
        dst,
        b,
        2,
        playout=True,
        jitter_capacity=64,
        jitter_prefetch=1,
        auth_users={"caller": password} if lookup == "static" else None,
    )
    names, filtered, tracks, ended = [], [], [], []
    incoming, pcm = asyncio.Queue(), asyncio.Queue()
    traces = []
    caller.set_trace_emitter(traces.append)
    ended_at_caller = asyncio.Queue()
    caller.on_client_disconnected(ended_at_caller.put_nowait)

    def resolve(user):
        names.append(user)
        return password if lookup == "resolver" else None

    async def check(call):
        await asyncio.sleep(0)
        filtered.append(call)

    desk.set_auth_resolver(resolve)
    desk.set_invite_filter(check)
    desk.on_call(incoming.put_nowait)
    desk.on_client_disconnected(ended.append)
    desk.video.on_session_ready(tracks.append)
    desk.on_audio_received(lambda session, frame: pcm.put_nowait((session, frame)))
    async with AsyncExitStack() as stack, asyncio.timeout(6):
        await start(stack, desk)
        await start(stack, caller)
        session = await caller.dial(
            "sip:desk@localhost",
            "sip:caller@localhost",
            (LOCAL, dst),
            auth=sip.SipDigestAuth("caller", password),
            timeout=3,
        )
        other = await incoming.get()
        assert names == ["caller"] and len(filtered) == 1
        assert filtered[0].invite.get_header("Authorization") is None
        assert not tracks and desk.video.get_session(other.id) is None
        await caller.send_audio(session, b"\x00\x10" * 1600)
        caller.end_of_response(session)
        owner, frame = await pcm.get()
        assert owner is other and frame.sample_rate == 8000 and any(frame.data)
        await desk.disconnect(other, cause=16, text="Done")
        assert ended == [other]
        assert await ended_at_caller.get() is session
        assert session.metadata["bye_reason"] == {"cause": 16, "text": "Done"}
        assert [trace.summary for trace in traces] == ["INVITE", "200 OK", "BYE"]
        assert traces[-1].direction == "inbound" and all(not t.raw for t in traces)
    assert ended == [other]


@pytest.mark.parametrize("video_enabled", [True, False])
async def test_sdp_video_lifecycle_user_agent_duplicate_audio_and_reason(
    video_enabled: bool,
) -> None:
    src, dst, a, v, media = udp_ports(1, 1, 2, 2, 4)
    desk = phone(
        dst,
        media,
        user_agent="RoomKitTest",
        server_name="test call",
        duplicate_tx=True,
        cn=True,
        cn_payload_type=105,
        supported_video_codecs=["H264"] if video_enabled else ["VP9"],
    )
    ready, ended, tracks, gone = [], [], [], []
    live = asyncio.Event()
    desk.on_session_ready(lambda _: live.set())
    desk.on_session_ready(ready.append)
    desk.on_client_disconnected(ended.append)
    desk.video.on_session_ready(tracks.append)
    desk.video.on_client_disconnected(gone.append)
    async with AsyncExitStack() as stack, asyncio.timeout(5):
        sock, audio, video = udp(stack, src), udp(stack, a), udp(stack, v)
        await start(stack, desk)
        target = (LOCAL, dst)
        wire = invite(src, a, v)
        sock.sendto(wire, target)
        answer = await final(sock)
        assert answer.status_code == 200
        assert answer.get_header("User-Agent") == "RoomKitTest"
        assert "s=test call" in answer.text
        assert ("m=video 0 " not in answer.text) == video_enabled
        ack = wire.split(b"Content-Type:")[0].replace(b"INVITE", b"ACK")
        sock.sendto(
            ack.replace(b"<sip:desk@localhost>", answer.get_header("To").encode())
            + b"Content-Length: 0\r\n\r\n",
            target,
        )
        await live.wait()
        (call,) = ready
        assert call.metadata.get("has_video", False) == video_enabled
        assert len(tracks) == int(video_enabled)
        loop = asyncio.get_running_loop()
        # A stale handle with the same ID must never write to this call.
        desk.send_audio_sync(copy(call), AudioChunk(data=bytes(320)))
        for n in (1, 2):
            desk.send_audio_sync(call, AudioChunk(data=bytes((0, n)) * 160))
        packets = [await loop.sock_recv(audio, 2048) for _ in range(4)]
        assert packets[0] == packets[2] and packets[0] != packets[1]
        assert packets[3][1] & 127 == 105
        if video_enabled:
            (track,) = tracks
            assert track.id == call.id
            await desk.video.send_video(track, b"\x65abc")
            assert (await loop.sock_recv(video, 2048))[12:] == b"\x65abc"
            await desk.video.disconnect(track)
        else:
            await desk.disconnect(call, cause=16, text="Done")
        bye = sip.SipMessage.parse(await loop.sock_recv(sock, 4096))
        assert bye.method == "BYE"
        if not video_enabled:
            assert "cause=16" in bye.get_header("Reason")
    assert gone == tracks and ended == ready


@pytest.mark.parametrize("allowed", [False, True])
async def test_media_relay_requires_explicit_permission(allowed: bool) -> None:
    src, dst, a, v, media = udp_ports(1, 1, 2, 2, 4)
    relay = "127.0.0.2"
    desk = phone(dst, media, trusted_media_ips=[relay] if allowed else None)
    async with AsyncExitStack() as stack, asyncio.timeout(4):
        sock = udp(stack, src)
        await start(stack, desk)
        sock.sendto(invite(src, a, v, relay), (LOCAL, dst))
        assert (await final(sock)).status_code == (200 if allowed else 488)


async def test_late_dial_result_cannot_reopen_a_call_after_bye() -> None:
    src, dst, a, b = udp_ports(1, 1, 2, 2)
    caller, desk = phone(src, a, 2), phone(dst, b, 2)
    ready, ended = [], []
    departed = asyncio.Event()
    incoming = asyncio.Queue()
    caller.on_call(ready.append)
    caller.on_client_disconnected(ended.append)
    caller.on_client_disconnected(lambda _: departed.set())
    desk.on_call(incoming.put_nowait)
    transport = caller._calls.transport

    class DelayedResult:
        def __getattr__(self, key):
            return getattr(transport, key)

        async def dial(self, options):
            handle = await transport.dial(options)
            await desk.disconnect(await incoming.get())
            await departed.wait()
            return handle

    async with AsyncExitStack() as stack, asyncio.timeout(5):
        await start(stack, desk)
        await start(stack, caller)
        # The SIP reader sees ready and BYE before the dial coroutine resumes.
        caller._calls.transport = DelayedResult()
        with pytest.raises(RuntimeError, match="ended"):
            await caller.dial("sip:desk@localhost", "sip:caller@localhost", (LOCAL, dst))
        assert len(ready) == 1 and ended == ready
        assert caller.get_session(ready[0].id) is None
