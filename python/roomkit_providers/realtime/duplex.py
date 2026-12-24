"""Single-session, interruptible RoomKit provider for a French voice cascade."""

from __future__ import annotations

import asyncio
from collections.abc import Callable
from contextlib import suppress
from dataclasses import dataclass, field
from time import monotonic
from typing import Any, Protocol
from weakref import ref

import numpy as np
from roomkit.providers.ai import AIContext, AIMessage, AIProvider
from roomkit.voice import (
    AudioChunk,
    AudioFrame,
    STTProvider,
    TTSProvider,
    VoiceBackend,
    VoiceSession,
    VoiceSessionState,
)
from roomkit.voice.pipeline.resampler import NumpyResamplerProvider
from roomkit.voice.pipeline.vad import VADEventType, VADProvider
from roomkit.voice.realtime import RealtimeVoiceProvider, VoiceInjectionResult

from ._duplex_alignment import heard_prefix, recent_words
from ._duplex_compat import DuplexTurn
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


# MLX accepts at most 30 seconds of mono 16 kHz PCM16 per passage.
_MAX_AUDIO = 30 * 32000


@dataclass
class Utterance:
    pcm: bytearray
    ready: asyncio.Event = field(default_factory=asyncio.Event)
    final: bool = False
    next_preview: int = 0
    during: Reply | None = None
    abandoned: bool = False

    def abandon(self) -> None:
        self.abandoned = True
        self.ready.set()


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
    trimming: asyncio.Task[None] | None = None
    sent_all: bool = False
    output_ended: bool = False
    played_ms: float = 0
    buffered_until: float = 0
    drained: asyncio.Event = field(default_factory=asyncio.Event)

    def confirmed_ms(self) -> int:
        lead = max(0.0, self.buffered_until - monotonic()) * 1000
        return max(0, min(self.sent // 48, int(self.played_ms - lead)))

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
    Pass the channel's transport for buffered playback. It must acknowledge
    played audio via on_audio_played. Without a transport the sink is assumed
    synchronous, but speech detected during output still delays finalization.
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
        transport: VoiceBackend | None = None,
        echo_floor: int = 0,
        trace: Callable[[str], None] | None = None,
    ) -> None:
        super().__init__()
        self.engine, self.stt, self.aligner = engine, stt, aligner
        self.tts, self.vad = tts, vad
        self.echo_floor, self.trace = echo_floor, trace
        self._resampler = NumpyResamplerProvider()
        self._voice: str | None = None
        self._lifecycle = asyncio.Lock()
        self._loop: asyncio.AbstractEventLoop | None = None
        self._listening = False
        self._tracked = transport is not None
        self.session: VoiceSession | None = None
        self.current: Utterance | None = None
        self.queue: asyncio.Queue[Utterance] = asyncio.Queue(maxsize=4)
        self.active: Reply | None = None
        self.worker: asyncio.Task[None] | None = None
        self.cutting: Reply | None = None
        self.failure = asyncio.Event()
        self.failed: Exception | None = None
        if transport is not None:
            if not transport.supports_playback_callback:
                raise ValueError("Le transport doit confirmer la lecture audio.")
            # Some backends keep observers for their entire lifetime and invoke
            # them on a device thread. Never mutate asyncio state on that thread.
            owner = ref(self)

            def played(session: VoiceSession, frame: AudioFrame) -> None:
                provider = owner()
                if provider is None or session is not provider.session:
                    return
                loop, reply = provider._loop, provider.active
                if loop is None or reply is None or reply.cut:
                    return
                meta = frame.metadata
                size = meta.get("played_bytes")
                if size is None:
                    size = len(frame.data) if any(frame.data) else 0
                ended = bool(meta.get("playback_ended"))
                if size > 0 or ended:
                    rate = frame.sample_rate * frame.channels * frame.sample_width
                    lead = float(meta.get("playback_buffer_ms", 0))
                    with suppress(RuntimeError):
                        loop.call_soon_threadsafe(
                            provider._played,
                            reply,
                            size * 1000 / rate,
                            ended,
                            monotonic() + lead / 1000,
                        )

            transport.on_audio_played(played)

    def _played(self, reply: Reply, ms: float, ended: bool, buffered_until: float) -> None:
        if reply is not self.active or reply.cut:
            return
        reply.played_ms += ms
        reply.buffered_until = buffered_until
        if reply.sent_all and (ended or reply.played_ms + 1e-6 >= reply.sent / 48):
            reply.drained.set()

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
        async with self._lifecycle:
            if (
                self.session is not None
                or tools
                or not server_vad
                or (input_sample_rate, output_sample_rate) != (16000, 24000)
            ):
                raise ValueError("Une session avec VAD du fournisseur, sans outils, en 16/24 kHz.")
            await self.engine.request("reset", system_prompt or "")
            session.state = VoiceSessionState.ACTIVE
            self._voice = voice
            self._loop = asyncio.get_running_loop()
            self.queue = asyncio.Queue(maxsize=4)
            self.failed = None
            self.failure.clear()
            self.session = session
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
            # VADs may silently discard short bursts after signalling a start.
            if self.current is not None:
                self.current.abandon()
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
            else:
                self.current.pcm.extend(audio)
        turn = self.current
        if turn is None:
            return
        if len(turn.pcm) > _MAX_AUDIO:
            turn.abandon()
            self.current = None
            self.vad.reset(session.id)
            await self._fire(self._error_callbacks, session, "duration", "Parole trop longue.")
        elif turn.final:
            self.current = None
        elif len(turn.pcm) >= turn.next_preview:
            turn.ready.set()
            turn.next_preview = len(turn.pcm) + 7680  # 240 ms at 16 kHz

    async def _consume(self, session: VoiceSession) -> None:
        queue = self.queue
        try:
            while self.session is session and self.queue is queue and not self.failure.is_set():
                turn = await queue.get()
                self._listening = True
                try:
                    await self._listen(session, turn)
                finally:
                    queue.task_done()
                    if self.queue is queue:
                        self._listening = False
                if self.queue is queue and self.active and not self._tracked:
                    await self._finish(session, self.active)
        except Exception as exc:
            if self.queue is queue:
                await self._fail(session, exc)

    async def _fail(self, session: VoiceSession, exc: Exception) -> None:
        if self.session is not session:
            return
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
        probed = False
        latest = ""
        while True:
            try:
                await asyncio.wait_for(turn.ready.wait(), 30)
            except TimeoutError:
                # An incomplete utterance must never hold the queue forever.
                turn.abandon()
                if self.current is turn:
                    self.current = None
                    self.vad.reset(session.id)
            if turn.abandoned:
                text = ""
                break
            turn.ready.clear()
            final = turn.final
            # Take the most recent cumulative buffer, dropping obsolete previews.
            audio = AudioChunk(data=bytes(turn.pcm), sample_rate=16000)
            result = await self.stt.transcribe(audio)
            if turn.abandoned:
                text = ""
                break
            text = result.text.strip()
            if text and (final or latest != text):
                self.debug(f"{'Final' if final else 'Partiel'}  {text}")
            changed = latest != text
            latest = text
            if previous is not None:
                # Re-evaluate each cumulative hypothesis, including revisions after a cut.
                recent = recent_words(previous.words, previous.sent // 48, len(audio.data) // 32)
                # The onset still matters for echo filtering after playback drains.
                # Only a response still playing can ask us to keep speaking.
                finished = self.active is not previous and not previous.cut
                text = overlap_text(text, recent, final=final, finished=finished)
                if turn.final and not final and not explicit_stop(text):
                    continue
                if not text:
                    decision.observe("keep", "", final)
                elif not accepted:
                    if finished:
                        take_turn = final
                    elif previous.cut or explicit_stop(text):
                        # An explicit stop does not wait for a second STT pass or model vote.
                        take_turn = decision.observe("stop", "", final)
                        if not previous.cut:
                            self.debug("Arrêt explicite")
                    else:
                        heard = heard_prefix(previous.text, previous.words, previous.confirmed_ms())
                        action = await self.engine.request(
                            "overlap", text, heard=heard, rest=previous.text[len(heard) :]
                        )
                        probed = True
                        if self.active is not previous:
                            # Playback ended while the model was voting. Its vote
                            # no longer applies, even if it just returned CONTINUE.
                            take_turn = final
                        else:
                            self.debug(f"Chevauchement  {action}")
                            take_turn = decision.observe(
                                "yield" if give_floor(text, action, final) else "wait",
                                " ".join(tokens(text)[:2]),
                                final,
                            )
                    if take_turn:
                        await self._accept(session, previous if probed else None)
                        accepted = True
            elif turn.final and not final:
                continue
            elif text and not accepted:
                await self._accept(session, None)
                accepted = True
            if session is not self.session:
                return
            if accepted and text and changed and not final and not stop_only(text):
                await self.engine.request("preview", text)
                previewed = True
            if final:
                break

        if not accepted:
            if probed and previous is not None and not previous.cut:
                await self.engine.request("end_overlap")
            if previous is not None and self.active is previous and not previous.cut:
                self.debug(f"Lecture maintenue  {latest}")
            return
        await self._fire(self._speech_end_callbacks, session)
        if session is not self.session:
            return
        if text:
            await self._fire(self._transcription_callbacks, session, text, "user", True)
            if session is not self.session:
                return
        if not text or stop_only(text):
            if previewed:
                await self.engine.request("cancel")
            return
        answer = await self.engine.request("answer", text)
        if session is not self.session:
            return
        if not answer:
            await self._fire(
                self._error_callbacks, session, "empty", "Le moteur est resté silencieux."
            )
            return
        reply = Reply(answer)
        self.active = reply
        reply.playback = asyncio.create_task(self._play(session, reply))

    def _cut(self, session: VoiceSession, reply: Reply) -> asyncio.Task[None]:
        # No await between taking ownership and publishing the shared task.
        # A simultaneous external interrupt and voice stop must sync only once.
        if reply.trimming is None:
            reply.cut = True
            self.cutting = reply
            reply.drained.set()
            reply.trimming = asyncio.create_task(self._trim(session, reply))
        return reply.trimming

    async def _accept(self, session: VoiceSession, previous: Reply | None) -> None:
        reply = self.active
        task = self._cut(session, reply) if reply else None
        # Signal the transport before waiting on any driver round trip.
        await self._fire(self._speech_start_callbacks, session)
        if session is not self.session:
            return
        if task:
            await asyncio.shield(task)
        elif previous and not previous.cut:
            await self.engine.request("end_overlap")

    async def truncate_audio(self, session: VoiceSession, audio_end_ms: int) -> None:
        reply = self.cutting
        if session is self.session and reply is not None and reply.position is None:
            reply.position = max(0, audio_end_ms)
            reply.measured.set()

    async def _trim(self, session: VoiceSession, reply: Reply) -> None:
        try:
            if reply.playback and not reply.sent and not reply.playback.done():
                reply.playback.cancel()
                await asyncio.gather(reply.playback, return_exceptions=True)
            await self.engine.request("end_overlap")
            if reply.sent:
                with suppress(TimeoutError):
                    await asyncio.wait_for(reply.measured.wait(), 0.12)
            if reply.alignment and not reply.alignment.done():
                done, _ = await asyncio.wait([reply.alignment], timeout=0.4)
                if not done:
                    reply.alignment.cancel()
                    await asyncio.gather(reply.alignment, return_exceptions=True)
            if session is not self.session:
                return
            prefix = reply.prefix()
            self.debug(f"Coupure  {reply.position} ms  {prefix!r}")
            await self.engine.request("sync", prefix)
            if prefix and session is self.session:
                await self._fire(
                    self._transcription_callbacks, session, prefix + "…", "assistant", True
                )
        finally:
            if reply.alignment and not reply.alignment.done():
                reply.alignment.cancel()
            if self.cutting is reply:
                self.cutting = None
            if self.active is reply:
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
        if session is not self.session:
            return
        ended = False
        try:
            pcm = bytearray()
            rate = 0
            stream = self.tts.synthesize_stream(reply.text, voice=self._voice)
            try:
                async for chunk in stream:
                    if reply.cut or session is not self.session:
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
                if reply.cut or session is not self.session:
                    return
                block = bytes(pcm[pos : pos + 960])
                await self._fire(self._audio_callbacks, session, block)
                if session is not self.session:
                    return
                reply.sent += len(block)
                reply.sent_all = pos + len(block) == len(pcm)
                due = max(due + len(block) / 48000, monotonic())
                await asyncio.sleep(max(0, due - monotonic()))
            if reply.cut or session is not self.session:
                return
            # EOR flushes the transport. It does not confirm physical playback.
            ended = True
            await self._fire(self._response_end_callbacks, session)
            reply.output_ended = True
            if session is not self.session or reply.cut:
                return
            if self._tracked:
                if reply.played_ms + 1e-6 < reply.sent / 48:
                    # A broken output device cannot hold the dialogue forever.
                    with suppress(TimeoutError):
                        await asyncio.wait_for(reply.drained.wait(), 5)
                delay = reply.buffered_until - monotonic()
                if delay > 0 and not reply.cut:
                    await asyncio.sleep(delay)
                if reply.cut or session is not self.session:
                    return
                if reply.played_ms + 1e-6 < reply.sent / 48:
                    # A transport can close early or stop reporting. Keep only
                    # actual acknowledgements, even without a new user turn.
                    reply.position = reply.confirmed_ms()
                    reply.measured.set()
                    await asyncio.shield(self._cut(session, reply))
                    return
            await self._finish(session, reply)
        except Exception as exc:
            await self._fail(session, exc)
        finally:
            if not ended and session is self.session:
                await self._fire(self._response_end_callbacks, session)

    async def _finish(self, session: VoiceSession, reply: Reply) -> None:
        if self.active is not reply or reply.cut or not reply.output_ended:
            return
        if not self._tracked and (self._listening or self.current or not self.queue.empty()):
            # A late recognition result can still receive truncate_audio.
            return
        self.active = None
        if reply.alignment and not reply.alignment.done():
            reply.alignment.cancel()
            await asyncio.gather(reply.alignment, return_exceptions=True)
        if session is self.session:
            await self._fire(self._transcription_callbacks, session, reply.text, "assistant", True)

    async def interrupt(self, session: VoiceSession) -> None:
        if session is self.session and self.active:
            task = self._cut(session, self.active)
            if asyncio.current_task() not in (task, self.active.playback):
                await asyncio.shield(task)

    async def _disconnect(self, session: VoiceSession) -> None:
        self.session = None
        self._loop = None
        tasks = [self.worker]
        if self.active:
            tasks.extend([self.active.playback, self.active.alignment, self.active.trimming])
        others = [t for t in tasks if t is not None and t is not asyncio.current_task()]
        for task in others:
            task.cancel()
        try:
            await asyncio.gather(*others, return_exceptions=True)
        finally:
            self.active = self.cutting = self.current = None
            self.worker = None
            self._listening = False
            self.queue = asyncio.Queue(maxsize=4)
            self.vad.reset(session.id)
            session.state = VoiceSessionState.ENDED

    async def disconnect(self, session: VoiceSession) -> None:
        async with self._lifecycle:
            if session is self.session:
                await self._disconnect(session)

    async def close(self) -> None:
        async with self._lifecycle:
            if self.session:
                await self._disconnect(self.session)

    async def inject_text(
        self, session: VoiceSession, text: str, *, role: str = "user", silent: bool = False
    ) -> VoiceInjectionResult:
        return VoiceInjectionResult(status="not_sent", reason="Entrée vocale uniquement")

    async def submit_tool_result(self, session: VoiceSession, call_id: str, result: str) -> None:
        raise NotImplementedError("Ce fournisseur ne prend pas en charge les outils.")
