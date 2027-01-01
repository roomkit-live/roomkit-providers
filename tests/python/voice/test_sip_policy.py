"""Verify SIP source and SDP destination checks independently of Digest."""

import asyncio
import secrets
import socket
from contextlib import AsyncExitStack

import pytest
from roomkit_providers.voice import SIPVoiceBackend

sip = pytest.importorskip("aiosipua")
pytest.importorskip("aiortp")

LOCAL = "127.0.0.1"


def udp(stack: AsyncExitStack) -> socket.socket:
    sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
    sock.setblocking(False)
    sock.bind((LOCAL, 0))
    return sock


def local_address() -> tuple[str, int]:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind((LOCAL, 0))
        return sock.getsockname()


async def final_status(sock: socket.socket) -> int:
    loop = asyncio.get_running_loop()
    while True:
        packet, _ = await loop.sock_recvfrom(sock, 4096)
        status = sip.SipMessage.parse(packet).status_code
        if status >= 200:
            return status


def invite(local: tuple[str, int], media: str) -> bytes:
    sdp = (
        "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=call\r\n"
        f"c=IN IP4 {media}\r\nt=0 0\r\nm=audio 19002 RTP/AVP 0\r\n"
    )
    return (
        "INVITE sip:desk@localhost SIP/2.0\r\n"
        f"Via: SIP/2.0/UDP {local[0]}:{local[1]};branch=z9hG4bKabc;rport\r\n"
        "From: <sip:caller@localhost>;tag=one\r\nTo: <sip:desk@localhost>\r\n"
        f"Call-ID: {secrets.token_hex(10)}\r\nCSeq: 1 INVITE\r\n"
        "Max-Forwards: 70\r\nContact: <sip:caller@localhost>\r\n"
        f"Content-Type: application/sdp\r\nContent-Length: {len(sdp)}\r\n\r\n{sdp}"
    ).encode()


async def test_listed_source_still_needs_digest_and_wrong_port_is_silent() -> None:
    loop = asyncio.get_running_loop()
    async with asyncio.timeout(3), AsyncExitStack() as stack:
        allowed, stranger = udp(stack), udp(stack)
        peers = [allowed.getsockname()]
        target = local_address()
        desk = SIPVoiceBackend(
            local_sip_addr=target,
            local_rtp_ip=LOCAL,
            auth_users={"caller": secrets.token_hex(16)},
            trusted_peers=peers,
        )
        peers.append(stranger.getsockname())
        await desk.start()
        stack.push_async_callback(desk.close)
        wire = invite(allowed.getsockname(), LOCAL)
        await loop.sock_sendto(stranger, wire, target)
        await loop.sock_sendto(allowed, wire, target)
        assert await final_status(allowed) == 401
        with pytest.raises(TimeoutError):
            await asyncio.wait_for(loop.sock_recvfrom(stranger, 4096), 0.15)


async def test_media_rejected_before_answer_and_empty_peers_block_outgoing() -> None:
    loop = asyncio.get_running_loop()
    async with asyncio.timeout(3), AsyncExitStack() as stack:
        pbx = udp(stack)
        peer = pbx.getsockname()
        target = local_address()
        desk = SIPVoiceBackend(local_sip_addr=target, trusted_peers=[peer])
        await desk.start()
        stack.push_async_callback(desk.close)
        await loop.sock_sendto(pbx, invite(peer, "192.0.2.1"), target)
        assert await final_status(pbx) == 488
        blocked = SIPVoiceBackend(local_sip_addr=(LOCAL, 0), trusted_peers=[])
        await blocked.start()
        stack.push_async_callback(blocked.close)
        with pytest.raises(ValueError, match="SIP peer"):
            await blocked.register(peer, username="desk", password=secrets.token_hex(16))
        with pytest.raises(ValueError, match="SIP peer"):
            await blocked.dial(
                to_uri="sip:desk@localhost", from_uri="sip:caller@localhost", proxy_addr=peer
            )


@pytest.mark.parametrize(
    "options",
    [
        {"trusted_peers": [(LOCAL, 0)]},
        {"trusted_peers": [("0.0.0.0", 5060)]},
        {"trusted_peers": [("example.invalid", 5060)]},
        {"trusted_media_ips": ["224.0.0.1"]},
        {"trusted_media_ips": ["255.255.255.255"]},
        {"trusted_media_ips": ["::1"]},
        {"trusted_media_ips": [], "symmetric_rtp": True},
    ],
)
def test_invalid_network_policy(options: dict) -> None:
    with pytest.raises(ValueError):
        SIPVoiceBackend(local_sip_addr=(LOCAL, 0), **options)


async def test_reinvite_to_unlisted_video_relay_keeps_original_call() -> None:
    from roomkit_providers.voice import SIPVideoBackend

    async with asyncio.timeout(5), AsyncExitStack() as stack:
        source = local_address()
        transport = sip.UdpSipTransport(local_addr=source)
        caller = sip.SipUAC(transport)
        phone = sip.SipUAS(transport, uac=caller)
        await phone.start()
        stack.push_async_callback(phone.stop)
        target = local_address()
        desk = SIPVideoBackend(local_sip_addr=target, local_rtp_ip=LOCAL, trusted_peers=[source])
        incoming = asyncio.Queue()
        ended = asyncio.Queue()
        desk.on_call(incoming.put_nowait)
        desk.on_call_disconnected(ended.put_nowait)
        await desk.start()
        stack.push_async_callback(desk.close)
        offer = sip.build_sdp(LOCAL, 19002, 0, "PCMU")
        offer.media.append(sip.build_video_sdp(LOCAL, 19004).video)
        call = caller.send_invite("sip:caller@localhost", "sip:desk@localhost", target, offer)
        await call.wait_answered(timeout=2)
        session = await incoming.get()

        responses = asyncio.Queue()
        transport.on_message = lambda message, _addr: responses.put_nowait(message)
        offer.video.connection = sip.build_video_sdp("192.0.2.1", 19004).connection
        assert offer.video_rtp_address == ("192.0.2.1", 19004)
        caller.send_reinvite(call.dialog, offer, target)
        assert (await responses.get()).status_code == 488
        assert desk.video.get_session(session.id) is not None
        call.hangup(caller)
        assert (await ended.get()).id == session.id
