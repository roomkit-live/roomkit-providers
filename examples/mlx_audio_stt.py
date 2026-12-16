"""Replay a mono 16 kHz WAV through RoomKit's streaming adapter and MLX Audio."""

from __future__ import annotations

import argparse
import asyncio
import wave
from collections.abc import AsyncIterator
from pathlib import Path

from roomkit.voice import AudioChunk
from roomkit.voice.stt import StreamingSTTAdapter
from roomkit_providers.stt.mlx_audio import MLXAudioSTTProvider


def read_wav(path: Path) -> bytes:
    with wave.open(str(path), "rb") as source:
        if (source.getframerate(), source.getsampwidth(), source.getnchannels()) != (16000, 2, 1):
            raise ValueError("Expected mono 16 kHz PCM16")
        if source.getnframes() > 30 * 16000:
            raise ValueError("Select one utterance of at most 30 seconds")
        return source.readframes(source.getnframes())


async def replay(pcm: bytes, start: float) -> AsyncIterator[AudioChunk]:
    clock = asyncio.get_running_loop().time
    for offset in range(0, len(pcm), 640):
        block = pcm[offset : offset + 640]
        await asyncio.sleep(max(0, start + (offset + len(block)) / 32000 - clock()))
        yield AudioChunk(data=block)


async def run(args: argparse.Namespace) -> None:
    pcm = await asyncio.to_thread(read_wav, args.audio)
    provider = MLXAudioSTTProvider(args.model_dir, args.python_executable, language=args.language)
    stt = StreamingSTTAdapter(provider)
    clock = asyncio.get_running_loop().time
    try:
        await stt.warmup()
        start = clock()
        async for result in stt.transcribe_stream(replay(pcm, start)):
            label = "final" if result.is_final else "preview"
            print(f"{clock() - start:.3f}s {label}  {result.text}", flush=True)
    finally:
        await stt.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audio", type=Path)
    parser.add_argument("--model-dir", type=Path, required=True)
    parser.add_argument("--python-executable", type=Path, required=True)
    parser.add_argument("--language", default="auto")
    asyncio.run(run(parser.parse_args()))
