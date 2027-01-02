"""Place a call through the isolated Asterisk fixture with the installed SIP extra."""

import asyncio
import os
import struct
from contextlib import AsyncExitStack

from aiosipua import SipDigestAuth
from roomkit.voice import VoiceSession
from roomkit_providers.voice import PT_PCMU, SIPVoiceBackend


def phone(port: int, media: int, peer: tuple[str, int] | None) -> SIPVoiceBackend:
    return SIPVoiceBackend(
        local_sip_addr=("0.0.0.0", port),
        local_rtp_ip="0.0.0.0",
        rtp_port_start=media,
        rtp_port_end=media + 4,
        supported_codecs=[PT_PCMU],
        trusted_peers=[peer] if peer else None,
        trusted_media_ips=["127.0.0.3"] if peer else None,
    )


async def check_unlisted_relay(pbx: tuple[str, int], password: str) -> None:
    caller = SIPVoiceBackend(
        local_sip_addr=("127.0.0.1", 25072),
        local_rtp_ip="127.0.0.1",
        trusted_peers=[pbx],
        rtp_port_start=19060,
        rtp_port_end=19062,
    )
    try:
        await caller.start()
        await caller.dial(
            to_uri=f"sip:600@{pbx[0]}:{pbx[1]}",
            from_uri="sip:caller@127.0.0.1",
            proxy_addr=pbx,
            auth=SipDigestAuth("caller", password),
            codec=PT_PCMU,
            timeout=4,
        )
    except ValueError as error:
        if "untrusted SIP media destination" not in str(error):
            raise
    else:
        raise AssertionError("Accepted an unlisted relay after Digest authentication")
    finally:
        await caller.close()


async def exchange(
    sender: SIPVoiceBackend,
    outgoing: VoiceSession,
    media: asyncio.Queue[tuple[str, bytes]],
    remote: VoiceSession,
    sample: int,
) -> None:
    await sender.send_audio(outgoing, struct.pack("<h", sample) * 1600)
    sender.end_of_response(outgoing)
    while True:
        session_id, data = await media.get()
        assert session_id == remote.id
        if any(abs(value - sample) < 110 for (value,) in struct.iter_unpack("<h", data)):
            return


async def call() -> None:
    if os.environ.get("ROOMKIT_PROVIDERS_NO_NETWORK") != "1":
        raise RuntimeError("Use the isolated Asterisk fixture")
    split = os.environ["ROOMKIT_TEST_SPLIT_PBX"] == "1"
    pbx = ("127.0.0.2" if split else "127.0.0.1", 25066)
    password = os.environ["ROOMKIT_TEST_PBX_PASSWORD"]
    if split:
        await check_unlisted_relay(pbx, password)
    caller = phone(25068, 19040, pbx if split else None)
    desk = phone(25070, 19050, pbx if split else None)
    other = phone(25074, 19070, pbx if split else None)
    arrivals = asyncio.Queue()
    other_media = asyncio.Queue()
    other.on_call(arrivals.put_nowait)
    other.subscribe_audio_received(
        lambda session, frame: other_media.put_nowait((session.id, frame.data))
    )
    incoming = asyncio.Queue()
    ended = asyncio.Queue()
    media = asyncio.Queue()
    desk.on_call(incoming.put_nowait)
    desk.on_call_disconnected(ended.put_nowait)
    desk.subscribe_audio_received(lambda session, frame: media.put_nowait((session.id, frame.data)))

    async with asyncio.timeout(10), AsyncExitStack() as stack:
        for endpoint in (caller, desk, other):
            stack.push_async_callback(endpoint.close)
            await endpoint.start()
        await desk.register(pbx, username="desk", password=password)
        await other.register(pbx, username="other", password=password)
        outgoing = await caller.dial(
            to_uri=f"sip:602@{pbx[0]}:{pbx[1]}",
            from_uri="sip:caller@127.0.0.1",
            proxy_addr=pbx,
            auth=SipDigestAuth("caller", password),
            codec=PT_PCMU,
            timeout=4,
        )
        remote = await incoming.get()
        await exchange(caller, outgoing, media, remote, 1000)
        target = f"sip:603@{pbx[0]}:{pbx[1]}"
        status = await caller.blind_transfer(outgoing, target, timeout=4)
        assert status == 200
        await caller.disconnect(outgoing)
        transferred = await arrivals.get()
        await exchange(other, transferred, media, remote, -2000)
        await exchange(desk, remote, other_media, transferred, 2000)
        await other.disconnect(transferred)
        assert (await ended.get()).id == remote.id


if __name__ == "__main__":
    asyncio.run(call())
