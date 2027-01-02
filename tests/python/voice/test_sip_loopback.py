"""Exercise the installed SIP and RTP engines over loopback, without a PBX."""

from __future__ import annotations

import asyncio
import os
import secrets
import socket
from contextlib import AsyncExitStack, ExitStack

import pytest
from roomkit.video import VideoFrame
from roomkit.voice import AudioChunk, VoiceSession
from roomkit_providers.voice import (
    PT_G722,
    PT_PCMA,
    PT_PCMU,
    RTPVoiceBackend,
    SIPVideoBackend,
    SIPVoiceBackend,
)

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


@pytest.mark.parametrize(
    ("bind", "advertised"),
    [
        (LOCAL, "192.0.2.33"),
        pytest.param(
            "0.0.0.0",
            None,
            marks=pytest.mark.skipif(
                os.getenv("ROOMKIT_PROVIDERS_NO_NETWORK") != "1",
                reason="wildcard sockets require the network namespace",
            ),
        ),
    ],
)
async def test_close_answers_registrar_challenge_before_stopping_udp(
    bind: str, advertised: str | None
) -> None:
    sip = pytest.importorskip("aiosipua")
    loop = asyncio.get_running_loop()
    (port,) = udp_ports(1)
    public = advertised or LOCAL
    phone = SIPVoiceBackend(
        local_sip_addr=(bind, port), local_rtp_ip=bind, advertised_ip=advertised
    )

    async def registrar(sock: socket.socket) -> None:
        for expires, challenge in (("300", False), ("0", True), ("0", False)):
            data, addr = await loop.sock_recvfrom(sock, 8192)
            msg = sip.SipMessage.parse(data)
            assert msg.method == "REGISTER"
            assert msg.get_header("expires") == expires
            assert addr == (LOCAL, port)
            assert f"{public}:{port}" in msg.get_header("via")
            assert f"{public}:{port}" in msg.get_header("contact")
            status = "401 Unauthorized" if challenge else "200 OK"
            headers = [f"SIP/2.0 {status}"]
            for key in ("Via", "From", "To", "Call-ID", "CSeq", "Contact"):
                headers.append(f"{key}: {msg.get_header(key)}")
            if challenge:
                headers.append(
                    f'WWW-Authenticate: Digest realm="pbx", nonce="{secrets.token_hex(16)}"'
                )
            elif expires == "0":
                assert msg.get_header("authorization")
            headers.extend(["Content-Length: 0", "", ""])
            await loop.sock_sendto(sock, "\r\n".join(headers).encode(), addr)

    async with asyncio.timeout(4), AsyncExitStack() as stack:
        sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        sock.setblocking(False)
        sock.bind((LOCAL, 0))
        await phone.start()
        stack.push_async_callback(phone.close)
        async with asyncio.TaskGroup() as group:
            group.create_task(registrar(sock))
            await phone.register(
                sock.getsockname(), username="desk", password=secrets.token_hex(16)
            )
            await phone.close()


async def test_advertised_address_applies_to_invite_headers_and_sdp() -> None:
    sip = pytest.importorskip("aiosipua")
    port, media = udp_ports(1, 2)
    public = "192.0.2.33"
    phone = SIPVoiceBackend(
        local_sip_addr=(LOCAL, port),
        local_rtp_ip=LOCAL,
        advertised_ip=public,
        rtp_port_start=media,
        rtp_port_end=media + 2,
    )
    async with asyncio.timeout(4), AsyncExitStack() as stack:
        sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        sock.setblocking(False)
        sock.bind((LOCAL, 0))
        await phone.start()
        stack.push_async_callback(phone.close)
        async with asyncio.TaskGroup() as group:
            pending = group.create_task(
                phone.dial(
                    to_uri=f"sip:desk@{LOCAL}",
                    from_uri=f"sip:caller@{LOCAL}",
                    proxy_addr=sock.getsockname(),
                    codec=PT_PCMU,
                )
            )
            data, addr = await asyncio.get_running_loop().sock_recvfrom(sock, 8192)
            pending.cancel()
        msg = sip.SipMessage.parse(data)
        assert addr == (LOCAL, port)
        assert msg.method == "INVITE"
        assert f"{public}:{port}" in msg.get_header("via")
        assert f"{public}:{port}" in msg.get_header("contact")
        assert f"c=IN IP4 {public}" in msg.text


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


async def test_g722_rtp_without_sip_uses_a_half_rate_media_clock() -> None:
    pytest.importorskip("aiortp")
    pytest.importorskip("G722")
    tx, rx = udp_ports(2, 2)
    phone = RTPVoiceBackend(local_addr=(LOCAL, tx), remote_addr=(LOCAL, rx), payload_type=PT_G722)
    audio: asyncio.Queue[tuple[int, bytes]] = asyncio.Queue()
    phone.on_audio_received(lambda _, frame: audio.put_nowait((frame.sample_rate, frame.data)))
    pcm = (1000).to_bytes(2, "little") * 320

    async def chunks():
        yield AudioChunk(data=pcm[:3], sample_rate=16000)
        yield AudioChunk(data=pcm[3:] + pcm, sample_rate=16000)

    async with asyncio.timeout(5), AsyncExitStack() as stack:
        stack.push_async_callback(phone.close)
        sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
        sock.bind((LOCAL, rx))
        sock.setblocking(False)
        loop = asyncio.get_running_loop()
        call = await phone.connect("room", "caller", "voice")
        await phone.send_audio(call, pcm * 2)
        await phone.send_audio(call, chunks())
        phone.send_audio_sync(call, AudioChunk(data=pcm * 2, sample_rate=16000))
        await phone.send_audio(call, pcm[:320])
        await phone.send_audio(call, pcm)
        previous = None
        for size in [160, 160, 160, 160, 160, 160, 80, 160]:
            packet, addr = await loop.sock_recvfrom(sock, 2048)
            assert packet[1] & 127 == PT_G722
            assert len(packet) == 12 + size
            timestamp = int.from_bytes(packet[4:8], "big")
            if previous is not None:
                assert timestamp == previous
            previous = (timestamp + size) & 0xFFFFFFFF
            await loop.sock_sendto(sock, packet, addr)
        rate, data = await audio.get()
        assert rate == 16000
        assert len(data) == len(pcm)
        assert 950 <= int.from_bytes(data[-2:], "little", signed=True) <= 1050
        assert call.metadata["clock_rate"] == 8000
        assert call.metadata["codec_sample_rate"] == 16000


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


@pytest.mark.skipif(
    "ROOMKIT_SIP_PEER" not in os.environ, reason="run via the Rust python_interop test"
)
@pytest.mark.parametrize("codec", [PT_PCMU, PT_PCMA, PT_G722])
@pytest.mark.parametrize("incoming", [False, True])
@pytest.mark.parametrize("authenticated", [False, True])
async def test_rust_phone(codec: int, incoming: bool, authenticated: bool) -> None:
    from aiosipua import SipDigestAuth

    if codec == PT_G722:
        pytest.importorskip("G722")
    expected_rate = 16000 if codec == PT_G722 else 8000
    password = secrets.token_hex(16) if authenticated else None
    env = os.environ.copy()
    env.pop("ROOMKIT_TEST_SIP_PASSWORD", None)
    if password:
        env["ROOMKIT_TEST_SIP_PASSWORD"] = password
    sip, media = udp_ports(1, 2)
    caller = SIPVoiceBackend(
        local_sip_addr=(LOCAL, sip),
        local_rtp_ip=LOCAL,
        rtp_port_start=media,
        rtp_port_end=media + 2,
        supported_codecs=[codec],
        auth_users={"caller": password} if password else None,
    )
    arrivals: asyncio.Queue[VoiceSession] = asyncio.Queue()
    departures: asyncio.Queue[VoiceSession] = asyncio.Queue()
    caller.on_call(arrivals.put_nowait)
    caller.on_call_disconnected(departures.put_nowait)
    received: asyncio.Queue[tuple[str, bytes, int]] = asyncio.Queue()
    digits: asyncio.Queue[tuple[str, str, float]] = asyncio.Queue()
    caller.subscribe_audio_received(lambda s, f: received.put_nowait((s.id, f.data, f.sample_rate)))
    caller.on_dtmf_received(lambda s, d: digits.put_nowait((s.id, d.digit, d.duration_ms)))

    async with asyncio.timeout(7), AsyncExitStack() as stack:
        stack.push_async_callback(caller.close)
        await caller.start()
        process = await asyncio.create_subprocess_exec(
            os.environ["ROOMKIT_SIP_PEER"],
            *([str(sip), str(codec)] if incoming else []),
            stdout=asyncio.subprocess.PIPE,
            env=env,
        )
        try:
            assert process.stdout is not None
            port = int(await process.stdout.readline())
            call = (
                await arrivals.get()
                if incoming
                else await caller.dial(
                    to_uri=f"sip:peer@{LOCAL}",
                    from_uri=f"sip:caller@{LOCAL}",
                    proxy_addr=(LOCAL, port),
                    codec=codec,
                    timeout=3,
                    auth=SipDigestAuth("caller", password) if password else None,
                )
            )
            await caller.send_audio(call, (1000).to_bytes(2, "little") * (expected_rate // 5))
            caller.end_of_response(call)
            for _ in range(6):
                target, pcm, rate = await received.get()
                assert target == call.id
                assert rate == expected_rate
                assert len(pcm) == expected_rate // 25
                assert -2100 <= int.from_bytes(pcm[-2:], "little", signed=True) <= -1900
            for digit in "11#":
                caller.send_dtmf(call, digit, duration_ms=160)
                assert await digits.get() == (call.id, digit, 160)
            if incoming:
                assert (await departures.get()).id == call.id
            else:
                await caller.disconnect(call)
            assert caller.get_session(call.id) is None
            assert (await process.wait()) == 0
            assert int(await process.stdout.readline()) == codec
            assert digits.empty()
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()


@pytest.mark.skipif(
    "ROOMKIT_SIP_PEER" not in os.environ, reason="run via the Rust python_interop test"
)
@pytest.mark.parametrize("signaling", [False, True])
async def test_rust_video(signaling: bool) -> None:
    """Send and receive a fragmented H.264 picture on a direct or negotiated stream."""
    sip = pytest.importorskip("aiosipua")
    rtp = pytest.importorskip("aiortp")
    src, audio, video = udp_ports(1, 2, 2)
    async with asyncio.timeout(8), AsyncExitStack() as stack:
        process = await asyncio.create_subprocess_exec(
            os.environ["ROOMKIT_SIP_PEER"],
            "video",
            *([] if signaling else [str(video)]),
            stdout=asyncio.subprocess.PIPE,
        )
        try:
            assert process.stdout is not None
            port = int(await process.stdout.readline())
            remote = (LOCAL, port)
            if signaling:
                transport = sip.UdpSipTransport(local_addr=(LOCAL, src))
                caller = sip.SipUAC(transport)
                phone = sip.SipUAS(transport, uac=caller)
                await phone.start()
                stack.push_async_callback(phone.stop)
                offer = sip.build_sdp(LOCAL, audio, PT_PCMU, "PCMU")
                offer.media.append(sip.build_video_sdp(LOCAL, video).video)
                call = caller.send_invite(f"sip:caller@{LOCAL}", f"sip:peer@{LOCAL}", remote, offer)
                await call.wait_answered(timeout=3)
                remote = call.sdp_answer.video_rtp_address
            sender = await rtp.VideoRTPSession.create((LOCAL, video), remote)
            stack.push_async_callback(sender.close)
            received: asyncio.Queue[tuple[bytes, int, bool]] = asyncio.Queue()
            sender.on_frame = lambda data, ts, key: received.put_nowait((data, ts, key))
            nal = b"\x65" + b"\x27" * 3600
            sender.send_frame([nal], timestamp=9000, keyframe=True)
            assert await received.get() == (nal, 9000, True)
            if signaling:
                call.hangup(caller)
            assert await process.wait() == 0
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()
