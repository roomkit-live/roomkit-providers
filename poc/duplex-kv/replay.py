"""Drive real-time RoomKit with local recorded French speech and a silent transport."""

from __future__ import annotations

import asyncio
import re
import wave
from decimal import Decimal
from pathlib import Path
from time import monotonic

from roomkit.voice import AudioFrame, VoiceSession
from roomkit.voice.realtime.mock import MockRealtimeTransport
from roomkit_providers.realtime.duplex import DuplexProvider

_NUMBERS = "zéro un deux trois quatre cinq six sept huit neuf dix".split()


def numbers(text: str) -> list[int]:
    """Read complete counting tokens, accepting digits and French words."""
    result = []
    for token in re.findall(r"\w+", text.casefold()):
        if token.isdecimal():
            result.append(int(token))
        elif token in _NUMBERS:
            result.append(_NUMBERS.index(token))
    return result


class ClockedTransport(MockRealtimeTransport):
    """The provider paces the PCM. Acknowledge every block at the test sink."""

    def __init__(self):
        super().__init__()
        self.played = []
        self.acknowledged = 0
        self.interrupted_at = 0

    def interrupt(self, session):
        self.interrupted_at = self.acknowledged // 48
        self.acknowledged = 0
        super().interrupt(session)

    @property
    def supports_playback_callback(self):
        return True

    def on_audio_played(self, callback):
        self.played.append(callback)
        return lambda: self.played.remove(callback)

    async def send_audio(self, session, audio):
        await super().send_audio(session, audio)
        self.acknowledged += len(audio)
        for callback in self.played:
            callback(
                session,
                AudioFrame(data=audio, sample_rate=24000, metadata={"played_bytes": len(audio)}),
            )

    def end_of_response(self, session):
        self.acknowledged = 0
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
    transport: ClockedTransport,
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
    if initial.position != transport.interrupted_at:
        raise RuntimeError("Position de coupure différente de la mesure du transport.")
    completed = numbers(
        " ".join(
            word["word"]
            for word in initial.words
            if Decimal(str(word["end"])) * 1000 <= transport.interrupted_at
        )
    )
    if not completed or completed != numbers(replies[0]) or completed[-1] >= 10:
        raise RuntimeError(f"Comptage entendu différent de la transcription {completed} {replies}")
    await play("fin")
    await until(lambda: len(replies) >= 2)
    last = completed[-1]
    if numbers(replies[1]) != [last]:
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
