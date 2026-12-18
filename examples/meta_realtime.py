"""Ask Muse about a demo shop. Set META_API_KEY before starting the call."""

from __future__ import annotations

import argparse
import asyncio
import os
from typing import Any

from pydantic import SecretStr
from roomkit import RealtimeVoiceChannel, RoomKit
from roomkit.voice import VoiceSession
from roomkit.voice.backends import LocalAudioBackend
from roomkit.voice.pipeline.aec import WebRTCAECProvider
from roomkit.voice.realtime import AIProviderReasoningBackend
from roomkit_providers.llm.meta import Meta, MetaConfig
from roomkit_providers.realtime.meta import MetaRealtimeConfig, MetaRealtimeProvider

SAMPLE_RATE = 24000
HOURS = {
    "name": "get_shop_hours",
    "description": "Look up opening hours for the demo shop in Montreal.",
    "parameters": {"type": "object", "properties": {}, "required": []},
}


async def lookup(name: str, arguments: dict[str, Any]) -> str:
    if name != HOURS["name"] or arguments:
        return "Unknown request"
    print("RoomKit looked up the demo shop hours.")
    return "The Montreal shop opens at 9 am and closes at 6 pm every day."


def voice_channel(key: SecretStr, transport: Any, *, hosted: bool) -> RealtimeVoiceChannel:
    """Run the tool through the channel in either delegation mode."""
    config = MetaRealtimeConfig(
        api_key=key,
        delegation="RESPONSES" if hosted else "CLIENT",
        delegation_instructions=(
            "## Delegated Backend Capabilities\n\nThe backend can use these tools:\n"
            "- get_shop_hours: Check Montreal shop hours. Delegate all hours questions."
        ),
    )
    backend = None
    if not hosted:
        # Substitute any RoomKit AI provider here. Its tools belong to the voice channel.
        backend = AIProviderReasoningBackend(
            Meta(MetaConfig(api_key=key, model="muse-ember-1.1", reasoning_effort="low")),
            system_prompt="Use get_shop_hours. Answer briefly in the caller's language.",
        )
    return RealtimeVoiceChannel(
        "voice",
        provider=MetaRealtimeProvider(config),
        transport=transport,
        voice=os.getenv("META_REALTIME_VOICE", "cedar"),
        input_sample_rate=SAMPLE_RATE,
        output_sample_rate=SAMPLE_RATE,
        system_prompt=(
            "Answer briefly in the caller's language. Delegate questions about the Montreal "
            "shop's opening hours. Never guess the hours."
        ),
        tools=[HOURS],
        tool_handler=lookup,
        reasoning_backend=backend,
    )


def local_audio(*, half_duplex: bool) -> LocalAudioBackend:
    """Cancel the sound actually played by the speaker before forwarding the mic."""
    aec = None
    if not half_duplex:
        try:
            aec = WebRTCAECProvider(sample_rate=SAMPLE_RATE)
        except ImportError:
            print("WebRTC AEC unavailable. Install 'roomkit[webrtc-aec]' to enable interruptions.")
    transport = LocalAudioBackend(
        input_sample_rate=SAMPLE_RATE,
        output_sample_rate=SAMPLE_RATE,
        block_duration_ms=10,  # Match WebRTC's capture and reference frames.
        aec=aec,
        mute_mic_during_playback=aec is None,
    )
    if aec is None:
        print("Half-duplex. The microphone is muted while Muse speaks.")
    else:
        print("WebRTC AEC3 enabled. You can interrupt Muse while it speaks.")
    return transport


async def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hosted", action="store_true", help="Let Meta run the reasoning model")
    parser.add_argument(
        "--half-duplex", action="store_true", help="Mute the microphone while Muse speaks"
    )
    args = parser.parse_args()
    key = os.getenv("META_API_KEY", "").strip()
    if not key:
        raise SystemExit("Set META_API_KEY to use Muse Realtime Voice.")

    transport = local_audio(half_duplex=args.half_duplex)
    channel = voice_channel(SecretStr(key), transport, hosted=args.hosted)
    kit = RoomKit()
    failed = asyncio.Event()

    def error(session: VoiceSession, code: str, message: str) -> None:
        print(f"Muse error ({code}). Ending the call.")
        failed.set()

    def transcript(session: VoiceSession, text: str, role: str, final: bool) -> None:
        if final:
            print(f"{role}  {text}", flush=True)

    channel.provider.on_error(error)
    channel.provider.on_transcription(transcript)
    try:
        kit.register_channel(channel)
        room = await kit.create_room()
        await kit.attach_channel(room.id, "voice")
        print("Sending microphone audio to Meta. Press Ctrl+C to hang up.")
        async with asyncio.timeout(120):
            session = await channel.start_session(room.id, "caller", connection=None)
            try:
                print("Ask when the Montreal shop closes. The call ends after two minutes.")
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
