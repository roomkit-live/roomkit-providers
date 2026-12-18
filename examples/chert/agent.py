"""French RoomKit voice demo. Use a microphone or replay a local WAV file."""

from __future__ import annotations

import argparse
import asyncio
import os
import shutil
import wave
from pathlib import Path

from roomkit import (
    AIChannel,
    ChannelCategory,
    HookExecution,
    HookResult,
    HookTrigger,
    RoomKit,
    VoiceChannel,
)
from roomkit.voice.audio_frame import AudioFrame
from roomkit.voice.backends import LocalAudioBackend, MockVoiceBackend
from roomkit.voice.backends.base import VoiceBackend
from roomkit.voice.pipeline import AudioPipelineConfig, SherpaOnnxVADConfig, SherpaOnnxVADProvider
from roomkit.voice.stt import SherpaOnnxSTTConfig, SherpaOnnxSTTProvider
from roomkit.voice.tts import StripEmoji
from roomkit_providers.llm.llamacpp import LlamaCpp, LlamaCppConfig
from roomkit_providers.tts.phonon import PhononTTSConfig, PhononTTSProvider

PROMPT = (
    "Tu es l'assistant vocal de RoomKit. Réponds en français en une ou deux phrases "
    "courtes et naturelles. N'utilise ni liste, ni emoji, ni mise en forme."
)
RATE = 16000
OUTPUT_RATE = 24000


def model_path() -> str:
    if path := os.getenv("LLM_MODEL"):
        model = Path(path).expanduser()
    else:
        cache = Path(os.getenv("HF_HUB_CACHE", "~/.cache/huggingface/hub")).expanduser()
        repo = cache / "models--jpacifico--Chocolatine-3B-Instruct-DPO-Revised-Q4_K_M-GGUF"
        model = next(repo.glob("snapshots/*/*.gguf"), None)
    if not model or not model.is_file():
        raise FileNotFoundError("Set LLM_MODEL to a local instruction-tuned GGUF file.")
    # Keep the .gguf symlink name so llama.cpp recognizes a local file.
    return str(model.absolute())


def local_model() -> LlamaCpp:
    binary = shutil.which("llama-server")
    if not binary:
        raise FileNotFoundError("Install llama.cpp and put llama-server on PATH.")
    return LlamaCpp(
        LlamaCppConfig(model=model_path(), binary=binary, context_size=4096, max_tokens=100)
    )


async def start(kit: RoomKit, backend: VoiceBackend, llm: LlamaCpp) -> str:
    """Create a separate conversation for each audio session."""
    vad = SherpaOnnxVADProvider(
        SherpaOnnxVADConfig.from_local_model(
            "ten-vad", sample_rate=RATE, silence_threshold_ms=600, min_speech_duration_ms=200
        )
    )
    stt = SherpaOnnxSTTProvider(
        SherpaOnnxSTTConfig.from_local_model("zipformer-fr-kroko-2025-08-06", sample_rate=RATE)
    )
    tts = PhononTTSProvider(PhononTTSConfig(model="phonon-40m-fr", language="fr"))
    voice = VoiceChannel(
        "voice",
        backend=backend,
        pipeline=AudioPipelineConfig(vad=vad),
        stt=stt,
        tts=tts,
        tts_filter=StripEmoji(),
    )
    kit.register_channel(voice)
    kit.register_channel(AIChannel("ai", provider=llm, system_prompt=PROMPT, max_tokens=100))
    room = await kit.create_room()
    await kit.attach_channel(room.id, "ai", category=ChannelCategory.INTELLIGENCE)
    await asyncio.gather(stt.warmup(), tts.warmup(), llm.start())
    await kit.attach_channel(room.id, "voice")
    return room.id


async def replay(
    kit: RoomKit, room_id: str, backend: MockVoiceBackend, source: Path, destination: Path
) -> None:
    """Substitute only the audio device. Run actual VAD, STT, AI and TTS."""
    spoken = asyncio.Event()

    @kit.hook(HookTrigger.AFTER_TTS, execution=HookExecution.ASYNC)
    async def finished(text, ctx):
        spoken.set()

    session = await kit.join(room_id, "voice", participant_id="demo")
    with wave.open(str(source), "rb") as wav:
        if wav.getparams()[:3] != (1, 2, RATE) or wav.getnframes() > 30 * RATE:
            raise ValueError("Expected a mono PCM16 WAV at 16 kHz up to 30 seconds.")
        pcm = wav.readframes(wav.getnframes()) + bytes(RATE * 3)
    size = RATE * 2 // 50
    for offset in range(0, len(pcm), size):
        frame = AudioFrame(data=pcm[offset : offset + size], timestamp_ms=offset * 500 / RATE)
        await backend.simulate_audio_received(session, frame)
        await asyncio.sleep(0.02)
    async with asyncio.timeout(45):
        await spoken.wait()
    audio = b"".join(data for _, data in backend.sent_audio)
    if not audio or not any(audio):
        raise RuntimeError("Empty spoken response")
    with wave.open(str(destination), "wb") as out:
        out.setparams((1, 2, OUTPUT_RATE, 0, "NONE", "not compressed"))
        out.writeframes(audio)


async def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--wav", type=Path, help="Replay a 16 kHz mono PCM16 WAV instead of the mic"
    )
    parser.add_argument("--out", type=Path, default=Path("reply.wav"))
    args = parser.parse_args()
    if args.wav and args.wav.resolve() == args.out.resolve():
        parser.error("Use separate input and output files")
    llm = local_model()
    kit = RoomKit()

    @kit.hook(HookTrigger.ON_TRANSCRIPTION)
    async def heard(event, ctx):
        print("Vous >", event.text, flush=True)
        return HookResult.allow()

    @kit.hook(HookTrigger.BEFORE_TTS)
    async def speak(text, ctx):
        print("RoomKit >", text, flush=True)
        return HookResult.allow()

    try:
        if args.wav:
            device = MockVoiceBackend()
            room_id = await start(kit, device, llm)
            await replay(kit, room_id, device, args.wav, args.out)
        else:
            mic = LocalAudioBackend(
                input_sample_rate=RATE,
                output_sample_rate=OUTPUT_RATE,
                channels=1,
                block_duration_ms=20,
                mute_mic_during_playback=True,
            )
            await start(kit, mic, llm)
            print("Parle à RoomKit en français. Ctrl+C pour quitter.", flush=True)
            await asyncio.Event().wait()
    finally:
        await kit.close()
        await llm.close()


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
