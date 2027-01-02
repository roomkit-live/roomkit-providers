"""Challenge, credential lookup and admission on a live native listener."""

import asyncio
import secrets

import pytest
from call_ports import LOCAL, udp_ports
from roomkit_providers.voice import SIPVoiceBackend
from test_sip import pair
from test_voice_session_lifecycle import desk

sip = pytest.importorskip("aiosipua")


def test_static_auth_tracks_the_native_snapshot():
    users = {"caller": secrets.token_hex(16)}
    backend = SIPVoiceBackend(auth_users=users)
    users.clear()
    assert backend.has_auth()


def test_change_credential_source():
    backend = SIPVoiceBackend(auth_users={})
    assert not backend.has_auth()
    backend.set_auth_resolver(lambda name: None)
    assert backend.has_auth()
    backend.set_auth_resolver(None)
    assert not backend.has_auth()


@pytest.mark.parametrize(
    "mode", ["override", "fallback", "wrong", "unknown", "failing", "disabled"]
)
async def test_credentials_and_filter_order(mode, caplog):
    password = secrets.token_hex(16)
    users = {"caller": password}
    if mode == "override":
        users["caller"] = secrets.token_hex(16)
    elif mode in ("unknown", "disabled"):
        users = {}
    names, admitted, traces = [], [], []

    def resolve(username):
        names.append(username)
        if mode == "failing":
            raise RuntimeError(password)
        if mode == "wrong":
            return secrets.token_hex(16)
        return password if mode == "override" else None

    async def allow(call):
        await asyncio.sleep(0)
        admitted.append(call)

    async with pair(auth_users=users) as (phone, peer, dial):
        peer.set_auth_resolver(resolve if mode != "disabled" else None)
        peer.set_invite_filter(allow)
        peer.set_trace_emitter(traces.append)
        phone.set_trace_emitter(traces.append)
        credentials = sip.SipDigestAuth("caller", password)
        if mode in ("wrong", "unknown", "failing"):
            with pytest.raises(RuntimeError):
                await dial(auth=credentials)
            assert not admitted and not traces
        else:
            call, leg = await dial(auth=credentials)
            assert len(admitted) == 1
            assert not admitted[0].invite.get_header("Authorization")
            assert len(traces) == 4 and all(not t.raw for t in traces)
            await phone.disconnect(call)
            await peer.disconnect(leg)
        assert names == ([] if mode == "disabled" else ["caller"])
        assert password not in repr(traces) + caplog.text


@pytest.mark.parametrize("result", [None, (486, "Busy Here"), (200, "OK"), "exception"])
async def test_invite_filter_fails_closed_and_supports_removal(result):
    async with pair() as (phone, peer, dial):
        ready = []
        peer.on_session_ready(ready.append)

        def filter_call(_):
            if result == "exception":
                raise LookupError
            return result

        peer.set_invite_filter(filter_call)
        if result is not None:
            with pytest.raises(
                RuntimeError, match="486" if result == (486, "Busy Here") else "500"
            ):
                await dial()
            assert not ready
            peer.set_invite_filter(None)
        _, leg = await dial()
        assert ready == [leg]


async def test_register_rejected():
    src, media = udp_ports(1, 2)
    backend = desk(src, media)
    loop = asyncio.get_running_loop()
    import socket

    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as server:
        server.bind((LOCAL, 0))
        server.setblocking(False)

        async def reject():
            wire, peer = await loop.sock_recvfrom(server, 8192)
            message = sip.SipMessage.parse(wire)
            assert message.method == "REGISTER"
            assert "example.test" in message.get_header("To")
            fields = [
                f"{key}: {message.get_header(key)}"
                for key in ("Via", "From", "To", "Call-ID", "CSeq")
            ]
            reply = "\r\n".join(["SIP/2.0 403 Forbidden", *fields, "Content-Length: 0", "", ""])
            await loop.sock_sendto(server, reply.encode(), peer)

        await backend.start()
        try:
            async with asyncio.timeout(3), asyncio.TaskGroup() as group:
                group.create_task(reject())
                with pytest.raises(RuntimeError, match="REGISTER failed: 403"):
                    await backend.register(
                        server.getsockname(),
                        username="desk",
                        password=secrets.token_hex(16),
                        domain="example.test",
                    )
        finally:
            await backend.close()
