"""Place a call through the isolated Asterisk fixture with the installed SIP extra."""

import asyncio
import os
import struct
from contextlib import AsyncExitStack

from aiosipua import SipDigestAuth
from roomkit_providers.voice import PT_PCMU, SIPVoiceBackend


def phone(port: int, media: int) -> SIPVoiceBackend:
    return SIPVoiceBackend(
        local_sip_addr=("0.0.0.0", port),
        local_rtp_ip="0.0.0.0",
        rtp_port_start=media,
        rtp_port_end=media + 4,
        supported_codecs=[PT_PCMU],
    )


async def call() -> None:
    if os.environ.get("ROOMKIT_PROVIDERS_NO_NETWORK") != "1":
        raise RuntimeError("Use the isolated Asterisk fixture")
    split = os.environ["ROOMKIT_TEST_SPLIT_PBX"] == "1"
    pbx = ("127.0.0.2" if split else "127.0.0.1", 25066)
    password = os.environ["ROOMKIT_TEST_PBX_PASSWORD"]
    caller = phone(25068, 19040)
    desk = phone(25070, 19050)
    incoming = asyncio.Queue()
    ended = asyncio.Queue()
    media = asyncio.Queue()
    desk.on_call(incoming.put_nowait)
    desk.on_call_disconnected(ended.put_nowait)
    desk.subscribe_audio_received(lambda session, frame: media.put_nowait((session.id, frame.data)))

    async with asyncio.timeout(10), AsyncExitStack() as stack:
        for endpoint in (caller, desk):
            stack.push_async_callback(endpoint.close)
            await endpoint.start()
        await desk.register(pbx, username="desk", password=password)
        outgoing = await caller.dial(
            to_uri=f"sip:602@{pbx[0]}:{pbx[1]}",
            from_uri="sip:caller@127.0.0.1",
            proxy_addr=pbx,
            auth=SipDigestAuth("caller", password),
            codec=PT_PCMU,
            timeout=4,
        )
        remote = await incoming.get()
        await caller.send_audio(outgoing, (1000).to_bytes(2, "little") * 1600)
        caller.end_of_response(outgoing)
        while True:
            session_id, data = await media.get()
            assert session_id == remote.id
            if any(950 <= value <= 1050 for (value,) in struct.iter_unpack("<h", data)):
                break
        await caller.disconnect(outgoing)
        assert (await ended.get()).id == remote.id


if __name__ == "__main__":
    asyncio.run(call())
