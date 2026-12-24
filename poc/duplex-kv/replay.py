"""Drive real-time RoomKit with local recorded French speech and a silent transport."""

from __future__ import annotations

import asyncio
import wave
from pathlib import Path
from time import monotonic

from roomkit.voice import AudioFrame, VoiceSession
from roomkit.voice.realtime.mock import MockRealtimeTransport
from roomkit_providers.realtime.duplex import DuplexProvider


class ClockedTransport(MockRealtimeTransport):
    """The provider paces the PCM. Acknowledge every block at the test sink."""

    def __init__(self):
        super().__init__()
        self.played = []

    @property
    def supports_playback_callback(self):
        return True

    def on_audio_played(self, callback):
        self.played.append(callback)
        return lambda: self.played.remove(callback)

    async def send_audio(self, session, audio):
        await super().send_audio(session, audio)
        for callback in self.played:
            callback(
                session,
                AudioFrame(data=audio, sample_rate=24000, metadata={"played_bytes": len(audio)}),
            )

    def end_of_response(self, session):
        for callback in self.played:
            callback(
                session, AudioFrame(data=b"", sample_rate=24000, metadata={"playback_ended": True})
            )


def read_pcm(path: Path) -> bytes:
    with wave.open(str(path)) as wav:
        if (wav.getframerate(), wav.getnchannels(), wav.getsampwidth()) != (16000, 1, 2):
            raise ValueError("PCM16 mono à 16 kHz requis.")
        return wav.readframes(wav.getnframes())


async def check(
    root: Path,
    models: Path,
    transport: MockRealtimeTransport,
    session: VoiceSession,
    provider: DuplexProvider,
) -> None:
    replies = []

    def observe(_, text, role, final):
        if final and role == "assistant":
            replies.append(text.casefold())

    provider.on_transcription(observe)

    async def play(name, *, limit=None, tail=1.2):
        path = (
            (root if name in {"paris", "count", "stop"} else models) / "samples" / (name + ".wav")
        )
        pcm = read_pcm(path)[:limit] + bytes(round(32000 * tail))
        start = monotonic()
        for i in range(0, len(pcm), 640):
            await transport.simulate_client_audio(session, pcm[i : i + 640].ljust(640, b"\0"))
            await asyncio.sleep(max(0, start + (i + 640) / 32000 - monotonic()))
            if provider.failed:
                raise provider.failed

    async def until(condition):
        async with asyncio.timeout(15):
            while not condition():
                if provider.failed:
                    raise provider.failed
                await asyncio.sleep(0.02)

    await play("count")
    await until(lambda: provider.active and provider.active.sent >= 14400)
    initial = provider.active
    await play("oui")
    if initial.cut or not transport.sent_audio:
        raise RuntimeError("L’acquiescement a coupé la lecture.")
    print("Acquiescement détecté sans couper le comptage.")
    if initial is not provider.active:
        raise RuntimeError("Comptage déjà terminé.")
    await play("stop", limit=22400)  # 700 ms, just the standalone instruction
    await until(lambda: initial.cut and bool(replies))
    if not initial.position or not replies[0].endswith("…"):
        raise RuntimeError(f"Position de coupure absente {replies}")
    print(f"Coupure à {initial.position} ms de lecture.")
    await play("fin")
    await until(lambda: len(replies) >= 2)
    last = replies[0].rstrip("…").split()[-1]
    if last not in replies[1] or last == "dix":
        raise RuntimeError(f"Reprise incorrecte {replies}")
    print(f"Mémoire vérifiée après la coupure au mot « {last} ».")
    await play("count")
    await until(lambda: provider.active and provider.active.sent >= 48000)
    second = provider.active
    await play("stop")
    await until(lambda: len(replies) >= 4)
    if not second.cut or replies[3].strip(" .!") != "bleu":
        raise RuntimeError(f"Interruption ou reprise incorrecte {replies}")
    print("La nouvelle demande a été traitée.")
    await play("paris")
    await until(lambda: len(replies) >= 5)
    if "paris" not in replies[4]:
        raise RuntimeError("Le tour suivant a échoué.")
    print("Essai réussi. Le microphone et la sortie audio sont restés fermés.")
