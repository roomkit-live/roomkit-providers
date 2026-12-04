#!/usr/bin/env python3
"""Capture one interrupted Gemini Live voice turn on RoomKit's Python provider."""

from __future__ import annotations

import asyncio
import base64
import json
from importlib.metadata import version
from pathlib import Path
from unittest.mock import patch

from capture_pins import pins_header
from roomkit.providers.gemini.realtime import GeminiLiveProvider
from roomkit.voice.base import VoiceSession, VoiceSessionState
from websockets.asyncio.client import connect
from websockets.asyncio.server import ServerConnection, serve
from wire_capture import roomkit_source

# The environment the script runs in (``capture_pins``).
PINS_FILE = "scripts/gemini_capture_requirements.txt"

FIXTURE = (
    Path(__file__).resolve().parents[1]
    / "crates/roomkit-providers-gemini/tests/fixtures/python_live_turn.json"
)
MODEL = "gemini-4-live"


async def capture(pinned: dict) -> dict:
    server_content = []
    observed = []
    heard = asyncio.Event()

    async def peer(socket: ServerConnection) -> None:
        setup = json.loads(await socket.recv())["setup"]
        assert setup["model"] == f"models/{MODEL}"
        await socket.send(json.dumps({"setupComplete": {}}))
        # google-genai 3.2 writes these protobuf field names in snake case.
        audio = json.loads(await socket.recv())["realtime_input"]["audio"]
        assert audio == {"data": "AQA=", "mime_type": "audio/pcm;rate=16000"}
        for content in [
            {"inputTranscription": {"text": "Hello", "finished": True}},
            {"modelTurn": {"parts": [{"inlineData": {"mimeType": "audio/pcm", "data": "AgA="}}]}},
            {"outputTranscription": {"text": "Good "}},
            {"outputTranscription": {"text": "morning"}},
            {"interrupted": True},
        ]:
            event = {"serverContent": content}
            server_content.append(content)
            await socket.send(json.dumps(event))
        await socket.wait_closed()

    def interrupted(_session: VoiceSession) -> None:
        observed.append(["response_end"])
        heard.set()

    async with serve(peer, "127.0.0.1", 0) as server:
        url = f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}"
        provider = GeminiLiveProvider(api_key="offline", model=MODEL)
        session = VoiceSession(
            id="call",
            room_id="room",
            channel_id="voice",
            participant_id="user",
            state=VoiceSessionState.CONNECTING,
        )
        provider.on_audio(
            lambda _, data: observed.append(["audio", base64.b64encode(data).decode()])
        )
        provider.on_transcription(lambda _, text, role, final: observed.append([role, text, final]))
        provider.on_speech_start(lambda _: observed.append(["speech_start"]))
        provider.on_response_start(lambda _: observed.append(["response_start"]))
        provider.on_response_end(interrupted)
        # Only the socket destination changes. The SDK constructs its own setup
        # and audio frames, and RoomKit dispatches the actual server events.
        with patch("google.genai.live.ws_connect", lambda *args, **kwargs: connect(url)):
            try:
                await provider.connect(session, provider_config={"preserve_context": True})
                await provider.send_audio(session, b"\x01\x00")
                await heard.wait()
            finally:
                await provider.disconnect(session)
                await provider.close()
    commit, dirty = roomkit_source()
    return {
        "roomkit_commit": commit,
        "roomkit_dirty": dirty,
        "google_genai": version("google-genai"),
        **pinned,
        "server_content": server_content,
        "callbacks": observed,
    }


async def main() -> None:
    pinned = pins_header(PINS_FILE)
    async with asyncio.timeout(10):
        data = await capture(pinned)
    FIXTURE.write_text(json.dumps(data, indent=1) + "\n")


if __name__ == "__main__":
    asyncio.run(main())
