"""Exercise the local audio backend with simulated devices and delayed speaker leakage."""

from __future__ import annotations

import asyncio
from time import monotonic

import numpy as np
from replay import read_pcm


class _Device:
    latency = 0.1

    def __init__(self, samplerate, **kwargs):
        self.rate = samplerate
        self.closed = False

    def start(self):
        self.started = monotonic()

    def abort(self):
        pass

    def close(self):
        self.closed = True


class _Speaker(_Device):
    def start(self):
        super().start()
        self.until = 0.0
        self.spans = []
        self.signal = b""

    @property
    def write_available(self):
        queued = int(max(0, self.until - monotonic()) * self.rate)
        return max(0, 4096 - queued)

    def write(self, pcm):
        self.signal += pcm
        now = monotonic()
        self.until = max(now, self.until) + len(pcm) / (self.rate * 2)
        if np.max(np.abs(np.frombuffer(pcm, dtype="<i2").astype(float))) > 170:
            if not self.spans or now - self.spans[-1][1] > 1.1:
                self.spans.append([now, now])
            self.spans[-1][1] = now
        return False


class _Mic(_Device):
    def start(self):
        super().start()
        self.received = 0
        self.buffer = b""

    @property
    def read_available(self):
        return max(0, int((monotonic() - self.started) * self.rate) - self.received)

    def read(self, frames):
        data, self.buffer = self.buffer[: frames * 2], self.buffer[frames * 2 :]
        samples = np.frombuffer(data.ljust(frames * 2, b"\0"), dtype="<i2").astype(float)
        speaker = self.devices.speaker
        if speaker and hasattr(speaker, "signal"):
            # Add 12% of the reference signal delayed by 120 ms.
            offset = int((self.started - speaker.started - 0.12) * self.rate)
            positions = np.arange(self.received, self.received + frames) + offset
            indices = (positions * speaker.rate / self.rate).astype(int)
            ref = np.frombuffer(speaker.signal, dtype="<i2")
            valid = (indices >= 0) & (indices < len(ref))
            samples[valid] += ref[indices[valid]] * 0.12
        self.received += frames
        return samples.clip(-32768, 32767).astype("<i2").tobytes(), False


class Devices:
    """In-memory sounddevice substitute for a single local session."""

    def __init__(self):
        self.speaker = self.mic = None

    def RawInputStream(self, **kwargs):
        self.mic = _Mic(**kwargs)
        self.mic.devices = self
        return self.mic

    def RawOutputStream(self, **kwargs):
        self.speaker = _Speaker(**kwargs)
        return self.speaker

    async def check(self, root, models, provider):
        answers = []

        def transcript(session, text, role, final):
            if role == "assistant" and final:
                answers.append(text.casefold())

        provider.on_transcription(transcript)

        async def wait(predicate):
            while not predicate():
                if provider.failed:
                    raise provider.failed
                await asyncio.sleep(0.04)

        async with asyncio.timeout(45):
            await wait(lambda: self.mic and hasattr(self.mic, "buffer"))
            await asyncio.sleep(1.8)
            self.mic.buffer = read_pcm(root / "samples/count.wav")
            await wait(lambda: len(self.speaker.spans) == 1)
            await asyncio.sleep(0.55)
            self.mic.buffer = read_pcm(models / "samples/oui.wav")
            await asyncio.sleep(1.9)
            if len(self.speaker.spans) != 1 or monotonic() - self.speaker.spans[0][1] >= 0.85:
                raise RuntimeError("Comptage interrompu par l’acquiescement.")
            command = read_pcm(root / "samples/stop.wav")
            cut = monotonic()
            self.mic.buffer = command
            await wait(lambda: len(answers) >= 2)
            delay = self.speaker.spans[0][1] - cut
            print(f"Dernier bloc actif après le début de la consigne — {delay * 1000:.0f} ms")
            if not -0.15 < delay < 1 or not answers[0].endswith("…"):
                raise RuntimeError("Coupure absente ou tardive.")
            if answers[1].strip(" .!") != "bleu":
                raise RuntimeError(f"Consigne de remplacement mal comprise — {answers}")
            await asyncio.sleep(1.2)
            self.mic.buffer = read_pcm(root / "samples/paris.wav")
            await wait(lambda: len(answers) >= 3)
            if "paris" not in answers[2]:
                raise RuntimeError(f"Tour suivant incorrect — {answers}")
