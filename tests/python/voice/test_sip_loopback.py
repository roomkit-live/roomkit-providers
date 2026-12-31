"""Exercise the installed SIP and RTP engines over loopback, without a PBX."""

from __future__ import annotations

import asyncio
import secrets
import socket
from contextlib import AsyncExitStack, ExitStack

import pytest
from roomkit.video import VideoFrame
from roomkit.voice import VoiceSession
from roomkit_providers.voice import PT_PCMU, RTPVoiceBackend, SIPVideoBackend, SIPVoiceBackend

LOCAL = "127.0.0.1"


def udp_ports(*sizes: int) -> list[int]:
    """Find disjoint loopback ranges for SIP and adjacent RTP/RTCP sockets."""

    def reserve(sockets: ExitStack, size: int) -> int:
        for _ in range(64):
            with ExitStack() as attempt:
                sock = attempt.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
                sock.bind((LOCAL, 0))
                port = sock.getsockname()[1]
                if port % 2 or port + size > 65536:
                    continue
                try:
                    for offset in range(1, size):
                        extra = attempt.enter_context(
                            socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                        )
                        extra.bind((LOCAL, port + offset))
                except OSError:
                    continue
                sockets.enter_context(attempt.pop_all())
                return port
        raise RuntimeError("No free loopback port range")

    with ExitStack() as sockets:
        return [reserve(sockets, size) for size in sizes]


def endpoints(password: str) -> tuple[SIPVoiceBackend, SIPVoiceBackend, int]:
    def phone(sip: int, rtp: int, users: dict[str, str] | None = None) -> SIPVoiceBackend:
        return SIPVoiceBackend(
            local_sip_addr=(LOCAL, sip),
            local_rtp_ip=LOCAL,
            rtp_port_start=rtp,
            rtp_port_end=rtp + 2,
            auth_users=users,
            supported_codecs=[PT_PCMU],
        )

    src, dst, tx, rx = udp_ports(1, 1, 2, 2)
    return phone(src, tx), phone(dst, rx, {"caller": password}), dst


async def exchange_media(
    sender: SIPVoiceBackend,
    source: VoiceSession,
    receiver: SIPVoiceBackend,
    target: VoiceSession,
) -> None:
    audio: asyncio.Queue[tuple[str, int, bytes]] = asyncio.Queue()
    unsubscribe = receiver.subscribe_audio_received(
        lambda session, frame: audio.put_nowait((session.id, frame.sample_rate, frame.data))
    )
    try:
        # One hundred milliseconds of non-silent PCM. G.711 quantizes the samples.
        await sender.send_audio(source, b"\x00\x10\x00\xf0" * 400)
        sender.end_of_response(source)
        session_id, rate, pcm = await audio.get()
        assert session_id == target.id
        assert rate == 8000
        assert any(pcm)
    finally:
        unsubscribe()


async def test_authenticated_call_audio_digits_and_remote_hangup() -> None:
    sip = pytest.importorskip("aiosipua")
    password = secrets.token_hex(16)
    caller, peer, destination = endpoints(password)
    incoming: asyncio.Queue[VoiceSession] = asyncio.Queue()
    ended: asyncio.Queue[VoiceSession] = asyncio.Queue()
    digits: asyncio.Queue[tuple[str, str]] = asyncio.Queue()
    peer.on_call(incoming.put_nowait)
    peer.on_call_disconnected(ended.put_nowait)
    peer.on_dtmf_received(lambda session, event: digits.put_nowait((session.id, event.digit)))

    async with asyncio.timeout(8), AsyncExitStack() as stack:
        for phone in (peer, caller):
            stack.push_async_callback(phone.close)
            await phone.start()
        outgoing = await caller.dial(
            to_uri=f"sip:peer@{LOCAL}",
            from_uri=f"sip:caller@{LOCAL}",
            proxy_addr=(LOCAL, destination),
            auth=sip.SipDigestAuth(username="caller", password=password),
            timeout=3,
        )
        remote = await incoming.get()
        await exchange_media(caller, outgoing, peer, remote)
        await exchange_media(peer, remote, caller, outgoing)
        for digit in ("1", "1", "#"):
            caller.send_dtmf(outgoing, digit)
            assert await digits.get() == (remote.id, digit)
        await caller.disconnect(outgoing)
        assert (await ended.get()).id == remote.id
        assert caller.get_session(outgoing.id) is None
        assert peer.get_session(remote.id) is None
        assert incoming.empty() and ended.empty() and digits.empty()


async def test_rtp_digits_without_sip() -> None:
    pytest.importorskip("aiortp")
    tx, rx = udp_ports(2, 2)
    sender = RTPVoiceBackend(local_addr=(LOCAL, tx), remote_addr=(LOCAL, rx))
    peer = RTPVoiceBackend(local_addr=(LOCAL, rx), remote_addr=(LOCAL, tx))
    digits: asyncio.Queue[tuple[str, str]] = asyncio.Queue()
    peer.on_dtmf_received(lambda session, event: digits.put_nowait((session.id, event.digit)))

    async with asyncio.timeout(5), AsyncExitStack() as stack:
        stack.push_async_callback(peer.close)
        stack.push_async_callback(sender.close)
        remote = await peer.connect("room", "peer", "voice")
        call = await sender.connect("room", "caller", "voice")
        for digit in ("1", "1", "#"):
            sender.send_dtmf(call, digit)
            assert await digits.get() == (remote.id, digit)
        assert digits.empty()


async def test_inbound_video_shares_the_sip_call() -> None:
    sip = pytest.importorskip("aiosipua")
    rtp = pytest.importorskip("aiortp")
    src, dst, audio, video, media = udp_ports(1, 1, 2, 2, 4)
    peer = SIPVideoBackend(
        local_sip_addr=(LOCAL, dst),
        local_rtp_ip=LOCAL,
        rtp_port_start=media,
        rtp_port_end=media + 4,
    )
    incoming: asyncio.Queue[VoiceSession] = asyncio.Queue()
    frames: asyncio.Queue[tuple[str, VideoFrame]] = asyncio.Queue()
    ended: asyncio.Queue[VoiceSession] = asyncio.Queue()
    peer.on_call(incoming.put_nowait)
    peer.on_call_disconnected(ended.put_nowait)
    peer.video.on_video_received(lambda track, frame: frames.put_nowait((track.id, frame)))

    transport = sip.UdpSipTransport(local_addr=(LOCAL, src))
    caller = sip.SipUAC(transport)
    phone = sip.SipUAS(transport, uac=caller)
    async with asyncio.timeout(8), AsyncExitStack() as stack:
        stack.push_async_callback(peer.close)
        await peer.start()
        stack.push_async_callback(phone.stop)
        await phone.start()
        offer = sip.build_sdp(LOCAL, audio, PT_PCMU, "PCMU")
        offer.media.append(sip.build_video_sdp(LOCAL, video).video)
        call = caller.send_invite(f"sip:caller@{LOCAL}", f"sip:peer@{LOCAL}", (LOCAL, dst), offer)
        await call.wait_answered(timeout=3)
        remote = await incoming.get()
        assert remote.metadata["has_video"]
        assert peer.video.get_session(remote.id) is not None
        sender = await rtp.VideoRTPSession.create((LOCAL, video), call.sdp_answer.video_rtp_address)
        stack.push_async_callback(sender.close)
        # Transport a synthetic IDR NAL. No camera or decoder is involved.
        nal = b"\x65\x01\x02\x03"
        sender.send_frame([nal], timestamp=9000, keyframe=True)
        track_id, frame = await frames.get()
        assert track_id == remote.id
        assert frame.codec == "h264" and frame.keyframe
        assert frame.data.endswith(nal)
        call.hangup(caller)
        assert (await ended.get()).id == remote.id
        assert peer.get_session(remote.id) is None
        assert peer.video.get_session(remote.id) is None
