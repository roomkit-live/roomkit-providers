#!/usr/bin/env python3
"""Record the Python GPT-Live provider against a local WebSocket peer.

Run it in the environment its ``PINS_FILE`` pins,
``scripts/openai_capture_requirements.txt``. The two delegation modes, a
startup rejection and a transport close exercise the same public provider API
as an application. The fixture contains synthetic audio only. The byte
tokenizer matches the two reference sessions.
"""

from __future__ import annotations

import asyncio
import base64
import json
import os
import sys
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from pathlib import Path
from typing import Any
from unittest.mock import patch

import websockets
from capture_pins import pins_header
from roomkit.providers.openai.live import HostedReasoning, OpenAILiveProvider
from roomkit.providers.openai.live_append import BYTES, tokenizer
from roomkit.voice.base import VoiceSession, VoiceSessionState
from websockets.asyncio.server import ServerConnection, serve
from wire_capture import roomkit_source

# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/openai_capture_requirements.txt"

type Event = dict[str, Any]

FIXTURE = (
    Path(__file__).resolve().parents[1]
    / "crates/roomkit-providers-openai/tests/fixtures/python_live_cases.json"
)
TOOL = {
    "name": "lookup",
    "description": "Look up the current test value.",
    "parameters": {"type": "object", "properties": {}},
}
PCM = b"\x00\x00\x10\x00"
DELEGATION = "delegation-1"
CALL = "call-1"


class Wire:
    def __init__(self, socket: ServerConnection) -> None:
        self.socket = socket
        self.frames = []

    async def receive(self, event_type: str) -> Event:
        event = json.loads(await self.socket.recv())
        assert event["type"] == event_type, (event_type, event)
        self.frames.append({"direction": "client", "event": event})
        return event

    async def send(self, event_type: str, **fields: Any) -> None:
        event = {"type": event_type, **fields}
        await self.socket.send(json.dumps(event))
        self.frames.append({"direction": "server", "event": event})

    async def client_close(self) -> None:
        # recv also fails the capture if there is unexpected data before close.
        try:
            extra = await self.socket.recv()
        except websockets.ConnectionClosedOK as closed:
            received = closed.rcvd
            if received is None:
                raise AssertionError("client disconnected without a close frame") from closed
            payload = (
                None
                if received.code == 1005
                else {"code": received.code, "reason": received.reason}
            )
            self.frames.append({"direction": "client_close", "event": payload})
        else:
            raise AssertionError(f"expected close, got {extra!r}")

    async def server_close(self) -> None:
        await self.socket.close(code=1011, reason="service unavailable")
        self.frames.append(
            {"direction": "server_close", "event": {"code": 1011, "reason": "service unavailable"}}
        )

    async def response(self, event_type: str, **fields: Any) -> None:
        await self.send(
            "response.event", delegation_id=DELEGATION, event={"type": event_type, **fields}
        )


@asynccontextmanager
async def local_endpoint() -> AsyncIterator[tuple[str, asyncio.Future[Wire]]]:
    connected = asyncio.get_running_loop().create_future()
    done = asyncio.Event()

    async def accept(socket: ServerConnection) -> None:
        connected.set_result(Wire(socket))
        await done.wait()

    async with serve(accept, "127.0.0.1", 0) as server:
        port = server.sockets[0].getsockname()[1]
        try:
            yield f"ws://127.0.0.1:{port}", connected
        finally:
            done.set()


class Observed:
    def __init__(self, provider: OpenAILiveProvider) -> None:
        self.events = []
        self.pending = asyncio.Queue()
        provider.on_delegation(lambda _s, did, mode: self.record("delegation", did, mode))
        provider.on_tool_call(lambda _s, cid, name, args: self.record("tool", cid, name, args))
        provider.on_audio(lambda _s, pcm: self.record("audio", base64.b64encode(pcm).decode()))
        provider.on_error(lambda _s, code, _message: self.record("error", code))
        provider.on_usage(lambda _s, usage: self.record("usage", usage.copy()))

    def record(self, kind: str, *fields: Any) -> None:
        self.events.append([kind, *fields])
        self.pending.put_nowait(kind)

    async def until(self, kind: str) -> None:
        while await self.pending.get() != kind:
            pass


async def delegation(
    wire: Wire,
    provider: OpenAILiveProvider,
    session: VoiceSession,
    observed: Observed,
    hosted: bool,
) -> None:
    target = "responses" if hosted else "client"
    await wire.send(
        "session.delegation.created",
        delegation={"type": "delegation", "id": DELEGATION, "target": target},
    )
    await observed.until("delegation")
    if hosted:
        await wire.response("response.created")
        await wire.response(
            "response.output_item.done",
            item={
                "type": "function_call",
                "call_id": CALL,
                "name": "lookup",
                "arguments": "{}",
                "status": "completed",
            },
        )
        await observed.until("tool")
        await provider.submit_tool_result(session, CALL, '{"value":"seven"}')
        await wire.receive("response.item.create")
        await wire.response(
            "response.completed",
            response={"model": "gpt-5.6-terra", "usage": {"input_tokens": 8, "output_tokens": 3}},
        )
        await wire.receive("response.create")
    else:
        await provider.submit_delegation_output(
            session, DELEGATION, "The value is seven.", spoken=True
        )
        await wire.receive("session.commentary.append")
        await wire.send("session.commentary.appended")


async def conversation(
    wire: Wire,
    provider: OpenAILiveProvider,
    session: VoiceSession,
    observed: Observed,
    hosted: bool,
    started: Event,
) -> None:
    await provider.send_audio(session, PCM)
    sent = await wire.receive("session.input_audio.append")
    assert sent["audio"] == base64.b64encode(PCM).decode()
    await wire.send("session.output_audio.delta", delta=base64.b64encode(PCM).decode())
    await observed.until("audio")
    await delegation(wire, provider, session, observed, hosted)
    async with asyncio.TaskGroup() as group:
        group.create_task(provider.disconnect(session))
        await wire.receive("session.close")
        await wire.send("session.closed", session=started, usage={"seconds": 5})
        await wire.client_close()


async def start(
    name: str, provider: OpenAILiveProvider, session: VoiceSession, observed: Observed
) -> None:
    # Consume an expected rejection inside this task so the peer can finish
    # observing the closing handshake before the task group exits.
    try:
        await provider.connect(
            session,
            system_prompt="Delegate lookups.",
            voice="marin",
            tools=[TOOL],
            input_sample_rate=16000,
            output_sample_rate=16000,
        )
    except ConnectionError as error:
        if name != "rejected_start":
            raise
        observed.record("connect_error", str(error))
    else:
        assert name != "rejected_start"


async def capture(name: str, url: str, connected: asyncio.Future[Wire]) -> Event:
    hosted = name == "hosted_tool_result"
    backend = (
        HostedReasoning(model="gpt-5.6-terra", instructions="Use the lookup tool.")
        if hosted
        else None
    )
    provider = OpenAILiveProvider(api_key="placeholder-not-a-key", base_url=url, delegation=backend)
    session = VoiceSession(
        id="session",
        room_id="room",
        channel_id="voice",
        participant_id="caller",
        state=VoiceSessionState.CONNECTING,
    )
    observed = Observed(provider)
    try:
        async with asyncio.TaskGroup() as group:
            connecting = group.create_task(start(name, provider, session, observed))
            wire = await connected
            config = (await wire.receive("session.start"))["session"]
            if name == "rejected_start":
                await wire.send(
                    "error",
                    error={
                        "type": "invalid_request_error",
                        "code": "bad_model",
                        "message": "unknown model",
                    },
                )
                await wire.client_close()
                await connecting
            else:
                started = {**config, "id": "session-1", "expires_at": 1}
                await wire.send("session.started", session=started)
                await connecting
                if name == "peer_closes":
                    await wire.server_close()
                    await observed.until("error")
                else:
                    await conversation(wire, provider, session, observed, hosted, started)
        return {
            "name": name,
            "frames": wire.frames,
            "expected": {"events": observed.events, "state": session.state.value},
        }
    finally:
        await provider.close()


async def main() -> None:
    pinned = pins_header(PINS_FILE)
    commit, dirty = roomkit_source()
    if not commit or dirty:
        raise RuntimeError("use an editable checkout with clean RoomKit sources")
    # This fixture covers the fallback the reference sessions actually used.
    # Hiding the optional module also prevents a first-run tokenizer download.
    with (
        patch.dict(os.environ, {"no_proxy": "127.0.0.1", "NO_PROXY": "127.0.0.1"}),
        patch.dict(sys.modules, {"tiktoken": None}),
    ):
        selected = await tokenizer()
        if selected is not BYTES:
            raise RuntimeError("expected the byte tokenizer used by the reference sessions")
        cases = []
        for name in (
            "hosted_tool_result",
            "integrator_delegation",
            "rejected_start",
            "peer_closes",
        ):
            async with asyncio.timeout(10), local_endpoint() as (url, connected):
                cases.append(await capture(name, url, connected))
    fixture = {
        "roomkit_commit": commit,
        "websockets_version": websockets.__version__,
        "tokenizer": "utf8-bytes",
        "source": "loopback",
        **pinned,
        "cases": cases,
    }
    FIXTURE.write_text(json.dumps(fixture, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    asyncio.run(main())
