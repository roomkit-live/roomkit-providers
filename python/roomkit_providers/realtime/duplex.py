"""Single-session, interruptible RoomKit provider for a French voice cascade."""

from __future__ import annotations

import asyncio
from collections.abc import Callable
from contextlib import suppress
from dataclasses import dataclass, field
from time import monotonic
from typing import Any, Protocol

import numpy as np
from roomkit.providers.ai import AIContext, AIMessage, AIProvider
from roomkit.voice import (
    AudioChunk,
    AudioFrame,
    DuplexTurn,
    STTProvider,
    TTSProvider,
    VoiceSession,
    VoiceSessionState,
)
from roomkit.voice.pipeline.resampler import NumpyResamplerProvider
from roomkit.voice.pipeline.vad import VADEventType, VADProvider
from roomkit.voice.realtime import RealtimeVoiceProvider, VoiceInjectionResult

from ._duplex_alignment import heard_prefix, recent_words
from ._duplex_dialogue import explicit_stop, give_floor, overlap_text, stop_only, tokens

__all__ = ["DuplexAIEngine", "DuplexEngine", "DuplexProvider"]


class DuplexEngine(Protocol):
    """One session with replaceable previews and an independent overlap probe.

    reset starts the session. preview and answer take cumulative text, cancel
    drops a preview. overlap receives the split response, end_overlap closes
    the probe. sync replaces the last answer with its confirmed prefix.
    """

    async def request(self, op: str, text: str = "", *, heard: str = "", rest: str = "") -> str: ...


class DuplexAIEngine:
    """Use an ordinary stateless RoomKit text provider on final transcripts.

    Provisional speech remains local. The French overlap policy handles stops
    immediately and waits for a final request otherwise. No tools or secondary
    inference calls are needed. The application owns the underlying provider.
    """

    def __init__(self, provider: AIProvider, *, history_turns: int = 12) -> None:
        if history_turns < 1:
            raise ValueError("history_turns must be positive")
        self._provider = provider
        self._limit = history_turns
        self._prompt = ""
        self._history: list[tuple[str, str]] = []
        self._can_sync = False

    async def request(self, op: str, text: str = "", *, heard: str = "", rest: str = "") -> str:
        if op == "reset":
            self._history.clear()
            self._prompt = text
            self._can_sync = False
        elif op == "answer":
            messages = []
            for question, answer in self._history:
                messages.append(AIMessage(role="user", content=question))
                if answer:
                    messages.append(AIMessage(role="assistant", content=answer))
            messages.append(AIMessage(role="user", content=text))
            response = await self._provider.generate(
                AIContext(messages=messages, system_prompt=self._prompt)
            )
            self._history.append((text, response.content))
            self._history = self._history[-self._limit :]
            self._can_sync = True
            return response.content
        elif op == "sync":
            if not self._can_sync or not self._history[-1][1].startswith(text):
                raise ValueError("invalid playback prefix")
            self._history[-1] = self._history[-1][0], text
            self._can_sync = False
        elif op == "overlap":
            return "HOLD"
        elif op not in {"preview", "cancel", "end_overlap"}:
            raise ValueError("unknown duplex operation")
        return ""


@dataclass
class Utterance:
    pcm: bytearray
    ready: asyncio.Event = field(default_factory=asyncio.Event)
    final: bool = False
    next_preview: int = 0
    during: Reply | None = None


@dataclass
class Reply:
    text: str
    words: list[dict[str, Any]] = field(default_factory=list)
    sent: int = 0
    cut: bool = False
    position: int | None = None
    measured: asyncio.Event = field(default_factory=asyncio.Event)
    playback: asyncio.Task[None] | None = None
    alignment: asyncio.Task[None] | None = None

    def prefix(self) -> str:
        # RoomKit reports actual played bytes when supported. Never assume audio
        # that has only been generated made it through the speaker queue.
        elapsed = self.sent // 48
        played = min(elapsed, self.position) if self.position is not None else 0
        return heard_prefix(self.text, self.words, played)


class DuplexProvider(RealtimeVoiceProvider):
    """One session with a French overlap policy and interchangeable providers.

    Inject an STT provider accepting complete mono 16 kHz PCM16 passages,
    a TTS returning mono PCM16 streams and a VAD configured for 16 kHz.
    The channel output is 24 kHz. Word timestamps from an optional second
    recognizer let the engine retain confirmed words after an interruption.
    The caller owns these dependencies and should close them after the channel.
    """

    def __init__(
        self,
        engine: DuplexEngine,
        stt: STTProvider,
        tts: TTSProvider,
        vad: VADProvider,
        *,
        aligner: STTProvider | None = None,
        echo_floor: int = 0,
        trace: Callable[[str], None] | None = None,
    ) -> None:
        super().__init__()
        self.engine, self.stt, self.aligner = engine, stt, aligner
        self.tts, self.vad = tts, vad
        self.echo_floor, self.trace = echo_floor, trace
        self._resampler = NumpyResamplerProvider()
        self._voice: str | None = None
        self._connecting = False
        self.session: VoiceSession | None = None
        self.current: Utterance | None = None
        self.queue: asyncio.Queue[Utterance] = asyncio.Queue(maxsize=4)
        self.active: Reply | None = None
        self.worker: asyncio.Task[None] | None = None
        self.cutting: Reply | None = None
        self.failure = asyncio.Event()
        self.failed: Exception | None = None

    @property
    def name(self) -> str:
        return "duplex"

    def debug(self, message: str) -> None:
        if self.trace:
            self.trace(f"  {monotonic():.3f}  {message}")

    async def connect(
        self,
        session: VoiceSession,
        *,
        system_prompt: str | None = None,
        voice: str | None = None,
        tools: list[dict[str, Any]] | None = None,
        temperature: float | None = None,
        input_sample_rate: int = 16000,
        output_sample_rate: int = 24000,
        server_vad: bool = True,
        provider_config: dict[str, Any] | None = None,
    ) -> None:
        if (
            self.session is not None
            or self._connecting
            or tools
            or not server_vad
            or (input_sample_rate, output_sample_rate) != (16000, 24000)
        ):
            raise ValueError("Une session avec VAD du fournisseur, sans outils, en 16/24 kHz.")
        self._connecting = True
        try:
            await self.engine.request("reset", system_prompt or "")
        finally:
            self._connecting = False
        self._voice = voice
        self.queue = asyncio.Queue(maxsize=4)
        self.failed = None
        self.failure.clear()
        self.session = session
        session.state = VoiceSessionState.ACTIVE
        self.worker = asyncio.create_task(self._consume(session))

    async def send_audio(self, session: VoiceSession, audio: bytes) -> None:
        if self.session is not session or self.failure.is_set():
            return
        if len(audio) % 2:
            raise ValueError("Trame PCM16 incomplète.")
        if self.echo_floor and audio:
            samples = np.frombuffer(audio, dtype="<i2").astype(np.float64)
            if samples @ samples < len(samples) * self.echo_floor**2:
                audio = bytes(len(audio))
        event = self.vad.process(AudioFrame(data=audio, sample_rate=16000), session.id)
        if event and event.type == VADEventType.SPEECH_START:
            if self.queue.full():
                self.current = None
                await self._fire(
                    self._error_callbacks, session, "busy", "Trop de demandes en attente."
                )
                return
            self.current = Utterance(bytearray(event.audio_bytes or audio), during=self.active)
            self.queue.put_nowait(self.current)
            self.debug("Début de voix")
        elif self.current is not None:
            if event and event.type == VADEventType.SPEECH_END:
                if event.audio_bytes:
                    self.current.pcm = bytearray(event.audio_bytes)
                else:
                    self.current.pcm.extend(audio)
                self.current.final = True
                self.current.ready.set()
                self.current = None
                return
            self.current.pcm.extend(audio)
        if self.current and len(self.current.pcm) >= self.current.next_preview:
            self.current.ready.set()
            self.current.next_preview = len(self.current.pcm) + 7680  # 240 ms at 16 kHz

    async def _consume(self, session: VoiceSession) -> None:
        try:
            while self.session is session and not self.failure.is_set():
                turn = await self.queue.get()
                try:
                    await self._listen(session, turn)
                finally:
                    self.queue.task_done()
        except Exception as exc:
            await self._fail(session, exc)

    async def _fail(self, session: VoiceSession, exc: Exception) -> None:
        self.failed = exc
        self.failure.set()
        await self._fire(self._error_callbacks, session, "local", str(exc))

    async def _listen(self, session: VoiceSession, turn: Utterance) -> None:
        # A queued utterance can outlive a previous interruption. A closed
        # response no longer has a cache entry on which to run an overlap probe.
        previous = self.active
        if previous is None and turn.during is not None and not turn.during.cut:
            previous = turn.during
        decision = DuplexTurn()
        accepted = False
        previewed = False
        latest = ""
        while True:
            await turn.ready.wait()
            turn.ready.clear()
            final = turn.final
            # Take the most recent cumulative buffer, dropping obsolete previews.
            audio = AudioChunk(data=bytes(turn.pcm), sample_rate=16000)
            result = await self.stt.transcribe(audio)
            text = result.text.strip()
            if turn.final and not final:
                continue
            if text and (final or latest != text):
                self.debug(f"{'Final' if final else 'Partiel'}  {text}")
            changed = latest != text
            latest = text
            if previous is not None:
                # Re-evaluate each cumulative hypothesis, including revisions after a cut.
                recent = recent_words(previous.words, previous.sent // 48, len(audio.data) // 32)
                text = overlap_text(text, recent, final=final)
                if not text:
                    decision.observe("keep", "", final)
                elif not accepted:
                    if previous.cut or explicit_stop(text):
                        # An explicit stop does not wait for a second STT pass or model vote.
                        take_turn = decision.observe("stop", "", final)
                        if not previous.cut:
                            self.debug("Arrêt explicite")
                    else:
                        heard = heard_prefix(previous.text, previous.words, previous.sent // 48)
                        action = await self.engine.request(
                            "overlap", text, heard=heard, rest=previous.text[len(heard) :]
                        )
                        self.debug(f"Chevauchement  {action}")
                        take_turn = decision.observe(
                            "yield" if give_floor(text, action, final) else "wait",
                            " ".join(tokens(text)[:2]),
                            final,
                        )
                    if take_turn:
                        await self.engine.request("end_overlap")
                        await self._accept(session)
                        accepted = True
            elif text and not accepted:
                await self._accept(session)
                accepted = True
            if accepted and text and changed and not final and not stop_only(text):
                await self.engine.request("preview", text)
                previewed = True
            if final:
                break

        if not accepted:
            if previous is not None:
                await self.engine.request("end_overlap")
                self.debug(f"Lecture maintenue  {latest}")
            return
        await self._fire(self._speech_end_callbacks, session)
        if text:
            await self._fire(self._transcription_callbacks, session, text, "user", True)
        if not text or stop_only(text):
            if previewed:
                await self.engine.request("cancel")
            return
        answer = await self.engine.request("answer", text)
        if not answer:
            await self._fire(
                self._error_callbacks, session, "empty", "Le moteur est resté silencieux."
            )
            return
        reply = Reply(answer)
        self.active = reply
        reply.playback = asyncio.create_task(self._play(session, reply))

    async def _accept(self, session: VoiceSession) -> None:
        reply = self.active
        if reply:
            reply.cut = True
            self.cutting = reply
        await self._fire(self._speech_start_callbacks, session)
        if reply:
            await self._trim(session, reply)

    async def truncate_audio(self, session: VoiceSession, audio_end_ms: int) -> None:
        reply = self.cutting
        if session is self.session and reply is not None and reply.position is None:
            reply.position = max(0, audio_end_ms)
            reply.measured.set()

    async def _trim(self, session: VoiceSession, reply: Reply) -> None:
        if reply.playback and reply.playback is not asyncio.current_task():
            # Stop a slow synthesizer before its first audio chunk.
            if not reply.sent and not reply.playback.done():
                reply.playback.cancel()
            await asyncio.gather(reply.playback, return_exceptions=True)
        if reply.sent:
            with suppress(TimeoutError):
                await asyncio.wait_for(reply.measured.wait(), 0.12)
        self.cutting = None
        if reply.alignment and not reply.alignment.done():
            done, _ = await asyncio.wait([reply.alignment], timeout=0.4)
            if not done:
                reply.alignment.cancel()
                with suppress(asyncio.CancelledError):
                    await reply.alignment
        prefix = reply.prefix()
        self.debug(f"Coupure  {reply.position} ms  {prefix!r}")
        await self.engine.request("sync", prefix)
        if prefix:
            await self._fire(
                self._transcription_callbacks, session, prefix + "…", "assistant", True
            )
        self.active = None

    async def _align(self, reply: Reply, pcm: bytes) -> None:
        if self.aligner is None:
            return

        try:
            samples = self._resampler.resample(
                AudioFrame(data=pcm, sample_rate=24000), 16000, 1, 2, "alignment"
            ).data
            result = await self.aligner.transcribe(AudioChunk(data=samples, sample_rate=16000))
            reply.words = result.words
            self.debug(f"Repères de lecture  {len(reply.words)} mots")
        except Exception as exc:
            self.debug(f"Horodatage indisponible  {exc}")

    async def _play(self, session: VoiceSession, reply: Reply) -> None:
        await self._fire(self._response_start_callbacks, session)
        try:
            pcm = bytearray()
            rate = 0
            stream = self.tts.synthesize_stream(reply.text, voice=self._voice)
            try:
                async for chunk in stream:
                    if reply.cut:
                        return
                    rate = rate or chunk.sample_rate
                    if (
                        rate <= 0
                        or chunk.sample_rate != rate
                        or chunk.channels != 1
                        or chunk.format != "pcm_s16le"
                        or len(chunk.data) % 2
                    ):
                        raise ValueError("Audio PCM invalide.")
                    pcm.extend(chunk.data)
            finally:
                if close := getattr(stream, "aclose", None):
                    await close()
            if pcm and rate != 24000:
                pcm = bytearray(
                    self._resampler.resample(
                        AudioFrame(data=bytes(pcm), sample_rate=rate), 24000, 1, 2, "playback"
                    ).data
                )
            if not pcm:
                raise RuntimeError("La synthèse n’a pas produit d’audio.")
            reply.alignment = asyncio.create_task(self._align(reply, bytes(pcm)))
            due = monotonic()
            for pos in range(0, len(pcm), 960):
                if reply.cut:
                    return
                block = bytes(pcm[pos : pos + 960])
                await self._fire(self._audio_callbacks, session, block)
                reply.sent += len(block)
                due = max(due + len(block) / 48000, monotonic())
                await asyncio.sleep(max(0, due - monotonic()))
            if not reply.cut:
                self.active = None
                await self._fire(
                    self._transcription_callbacks, session, reply.text, "assistant", True
                )
        except Exception as exc:
            await self._fail(session, exc)
        finally:
            if not reply.cut and reply.alignment:
                reply.alignment.cancel()
                with suppress(asyncio.CancelledError):
                    await reply.alignment
            await self._fire(self._response_end_callbacks, session)

    async def interrupt(self, session: VoiceSession) -> None:
        if session is self.session and self.active and not self.active.cut:
            reply = self.active
            reply.cut = True
            self.cutting = reply
            await self._trim(session, reply)

    async def disconnect(self, session: VoiceSession) -> None:
        if session is not self.session:
            return
        self.session = None
        tasks = [self.worker]
        if self.active:
            tasks.extend([self.active.playback, self.active.alignment])
        tasks = [t for t in tasks if t is not asyncio.current_task()]
        for task in tasks:
            if task:
                task.cancel()
        await asyncio.gather(*(t for t in tasks if t), return_exceptions=True)
        self.active = self.cutting = self.current = None
        self.worker = None
        self.queue = asyncio.Queue(maxsize=4)
        self.vad.reset(session.id)
        session.state = VoiceSessionState.ENDED

    async def close(self) -> None:
        if self.session:
            await self.disconnect(self.session)

    async def inject_text(
        self, session: VoiceSession, text: str, *, role: str = "user", silent: bool = False
    ) -> VoiceInjectionResult:
        return VoiceInjectionResult(status="not_sent", reason="Entrée vocale uniquement")

    async def submit_tool_result(self, session: VoiceSession, call_id: str, result: str) -> None:
        raise NotImplementedError("Ce fournisseur ne prend pas en charge les outils.")
