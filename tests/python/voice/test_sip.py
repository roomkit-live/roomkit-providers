"""Session routing and lifecycle with real UDP signaling and RTP media."""

from __future__ import annotations

import asyncio
from contextlib import AsyncExitStack, asynccontextmanager
from copy import copy

import pytest
from call_ports import LOCAL, udp_ports
from roomkit.voice import VoiceCapability, VoiceSessionState
from roomkit_providers.voice import PT_G722, PT_PCMA, PT_PCMU, SIPVoiceBackend
from test_voice_session_lifecycle import desk


@asynccontextmanager
async def pair(**kwargs):
    src, dst, tx, rx = udp_ports(1, 1, 4, 4)
    phone = desk(src, tx)
    peer = desk(dst, rx, **kwargs)
    answered = asyncio.Queue()
    peer.on_call(answered.put_nowait)
    async with asyncio.timeout(6), AsyncExitStack() as stack:
        for endpoint in (phone, peer):
            stack.push_async_callback(endpoint.close)
            await endpoint.start()

        async def dial(**options):
            call = await phone.dial(
                "sip:desk@localhost", "sip:caller@localhost", (LOCAL, dst), **options
            )
            return call, await answered.get()

        yield phone, peer, dial


def test_voice_defaults():
    phone = SIPVoiceBackend()
    assert phone.name == "SIP"
    assert phone.capabilities & VoiceCapability.INTERRUPTION
    assert phone.capabilities & VoiceCapability.DTMF_SIGNALING
    assert (PT_PCMU, PT_PCMA, PT_G722) == (0, 8, 9)
    assert not phone.has_auth()
    assert phone.supports_playback_callback
    with pytest.raises(ValueError, match="symmetric_rtp.*trusted_media_ips"):
        SIPVoiceBackend(symmetric_rtp=True)


async def test_routing_and_room_rebinding_retain_the_original_call():
    async with pair() as (phone, peer, dial):
        ready, ended, again = [], [], []
        peer.on_session_ready(ready.append)
        peer.on_call_disconnected(ended.append)
        unsubscribe = peer.on_client_disconnected(again.append)
        call, leg = await dial(
            room_id="out",
            channel_id="line",
            extra_headers={"X-Room-ID": "in", "X-Session-ID": "session", "X-Flag": "flag"},
        )
        assert (call.room_id, call.channel_id) == ("out", "line")
        assert (leg.id, leg.participant_id, leg.room_id) == ("session", "session", "in")
        assert ready == [leg]
        assert {key.lower(): v for key, v in leg.metadata["x_headers"].items()}["x-flag"] == "flag"
        assert leg.metadata["caller_user"] == "caller"
        assert peer.get_session(leg.id) is leg
        assert peer.list_sessions("in") == [leg]
        for metadata in [None, {"session_id": "wrong"}]:
            with pytest.raises(ValueError, match="session_id"):
                await peer.connect("next", "p", "audio", metadata=metadata)
        assert await peer.connect("next", "p", "audio", metadata={"session_id": leg.id}) is leg
        assert not peer.list_sessions("in") and peer.list_sessions("next") == [leg]
        assert leg.channel_id == "audio"
        await peer.disconnect(copy(leg))
        assert not ended
        await peer.disconnect(leg, cause=16, text="Cleared")
        await peer.disconnect(leg)
        assert ended == again == [leg]
        assert leg.state == VoiceSessionState.ENDED
        unsubscribe()
        assert not peer.list_sessions("next")
        await phone.disconnect(call)


@pytest.mark.parametrize("limit", [0, 1])
async def test_duplicate_id_or_capacity_never_replaces_a_call(limit):
    async with pair(max_sessions=limit) as (phone, peer, dial):
        headers = {"X-Session-ID": "shared"}
        call, first = await dial(extra_headers=headers)
        with pytest.raises(RuntimeError, match="503" if limit else "486"):
            await dial(extra_headers=headers)
        assert peer.get_session("shared") is first
        assert phone.get_session(call.id) is call
        if not limit:
            _, other = await dial(extra_headers={"X-Session-ID": "other"})
            assert peer.get_session("other") is other
        left = asyncio.Event()
        peer.on_call_disconnected(lambda _: left.set())
        await phone.disconnect(call)
        await left.wait()
        _, second = await dial(extra_headers=headers)
        await peer.disconnect(first)
        assert peer.get_session("shared") is second and second is not first


@pytest.mark.parametrize("media", [False, True])
async def test_silence_watchdogs_release_the_slot(media):
    async with pair(max_sessions=1, rtp_establishment_timeout=0.6, rtp_inactivity_timeout=0.25) as (
        phone,
        peer,
        dial,
    ):
        lost = asyncio.Queue()
        peer.on_call_disconnected(lost.put_nowait)
        call, leg = await dial()
        if media:
            await phone.send_audio(call, b"\x10\x00" * 800)
            phone.end_of_response(call)
        assert await lost.get() is leg
        assert leg.metadata["disconnect_reason"] == (
            "media_lost" if media else "media_not_established"
        )
        assert peer.get_session(leg.id) is None
        _, new = await dial()
        assert new is not leg
