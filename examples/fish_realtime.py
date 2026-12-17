"""Talk to Fish Audio with a headset and a demo order lookup. Set FISH_API_KEY."""

from __future__ import annotations

import asyncio
import os
from typing import Any

from pydantic import SecretStr
from roomkit import RealtimeVoiceChannel, RoomKit
from roomkit.voice import VoiceSession
from roomkit_providers.realtime.fish_audio import FishAudioRealtimeConfig, FishAudioRealtimeProvider

ORDER_STATUS = {
    "name": "get_order_status",
    "description": "Look up a demo order using the four digits supplied by the caller.",
    "parameters": {
        "type": "object",
        "properties": {"order_number": {"type": "string", "pattern": "^[0-9]{4}$"}},
        "required": ["order_number"],
    },
}


async def lookup(name: str, arguments: dict[str, Any]) -> str:
    number = arguments.get("order_number")
    if name != "get_order_status" or not isinstance(number, str):
        return "Ask for a four-digit order number."
    return {"1042": "shipped", "0073": "processing"}.get(number, "Order not found.")


async def main() -> None:
    key = os.environ.get("FISH_API_KEY", "").strip()
    if not key:
        raise SystemExit("Set FISH_API_KEY to use Fish Audio Realtime.")

    from roomkit.voice.backends import LocalAudioBackend

    config = FishAudioRealtimeConfig(api_key=SecretStr(key), language=os.getenv("FISH_LANGUAGE"))
    provider = FishAudioRealtimeProvider(config)
    failed = asyncio.Event()

    def error(session: VoiceSession, code: str, message: str) -> None:
        print(f"Fish Audio error ({code}). Ending the call.")
        failed.set()

    def transcript(session: VoiceSession, text: str, role: str, final: bool) -> None:
        if final:
            print(f"{role}  {text}", flush=True)

    provider.on_error(error)
    provider.on_transcription(transcript)
    transport = LocalAudioBackend(
        input_sample_rate=24000,
        output_sample_rate=24000,
        block_duration_ms=20,
        rt_prebuffer_ms=60,
        mute_mic_during_playback=False,
    )
    channel = RealtimeVoiceChannel(
        "voice",
        provider=provider,
        transport=transport,
        voice=os.getenv("FISH_VOICE_ID"),
        input_sample_rate=24000,
        output_sample_rate=24000,
        system_prompt=(
            "Answer briefly in the caller's language. For an order, ask for the four-digit "
            "number if needed, then call get_order_status. Never guess its status."
        ),
        tools=[ORDER_STATUS],
        tool_handler=lookup,
    )
    print("Sending microphone audio to Fish Audio. Wear headphones. Press Ctrl+C to hang up.")
    kit = RoomKit()
    try:
        kit.register_channel(channel)
        room = await kit.create_room()
        await kit.attach_channel(room.id, "voice")
        async with asyncio.timeout(120):
            session = await channel.start_session(room.id, "caller", connection=None)
            try:
                print("Ask about order 1042 or 0073. This demo ends after two minutes.")
                await failed.wait()
                raise SystemExit(1)
            finally:
                await channel.end_session(session)
    except TimeoutError:
        print("Call timed out.")
    finally:
        await kit.close()


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
