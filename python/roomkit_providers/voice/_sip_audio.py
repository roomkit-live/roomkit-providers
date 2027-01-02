"""SIP audio I/O, DTMF, diagnostics, and session lifecycle mixin."""

from __future__ import annotations

import asyncio
import logging
import time
from collections.abc import AsyncIterator
from typing import Any

from roomkit.telemetry import Attr, NoopTelemetryProvider, SpanKind
from roomkit.voice import AudioChunk, AudioFrame, VoiceSession

from roomkit_providers.voice._pacer import OutboundAudioPacer
from roomkit_providers.voice._sip_types import (
    SIPSessionState,
    logger,
)

from ._support import _play_to_end, log_content, log_task_exception

__all__ = ["SIPAudioMixin"]


def _format_q850_reason(cause: int | None, text: str | None) -> str | None:
    """Build an RFC 3326 ``Reason`` header value for a Q.850 cause.

    Returns a header value like ``Q.850 ;cause=21 ;text="Call rejected"``
    when ``cause`` is provided, ``None`` otherwise. Quotes in the text
    are stripped to avoid breaking the header syntax.
    """
    if cause is None:
        return None
    if text:
        safe_text = text.replace('"', "").replace("\r", " ").replace("\n", " ").strip()
        return f'Q.850 ;cause={cause} ;text="{safe_text}"'
    return f"Q.850 ;cause={cause}"


class SIPAudioMixin:
    """Adapt call PCM to the SDK's audio frames and playback callbacks."""

    _session_states: dict[str, SIPSessionState]
    _audio_received_callback: Any
    _audio_subscribers: list[Any]
    _dtmf_callbacks: list[Any]
    _disconnect_callbacks: list[Any]
    _trace_emitter: Any
    _outbound_silence_fill: bool
    _audio_played_callbacks: list[Any]
    _pacer_prebuffer_ms: float
    _pacer_jitter_headroom_ms: float

    async def connect(
        self,
        room_id: str,
        participant_id: str,
        channel_id: str,
        *,
        metadata: dict[str, Any] | None = None,
    ) -> VoiceSession:
        """Return a pre-created session by metadata lookup."""
        metadata = metadata or {}
        session_id = metadata.get("session_id")
        state = self._session_states.get(session_id) if session_id else None
        if session_id and state is not None:
            session = state.session
            session.room_id = room_id
            session.channel_id = channel_id

            telemetry = getattr(self, "_telemetry", None) or NoopTelemetryProvider()
            with telemetry.span(
                SpanKind.BACKEND_CONNECT,
                "backend.connect",
                room_id=room_id,
                session_id=session_id,
                attributes={Attr.BACKEND_TYPE: "SIP"},
            ):
                pass  # SIP session pre-created during INVITE

            return session

        raise ValueError(
            "SIPVoiceBackend.connect() requires metadata['session_id'] "
            "matching a pre-created session from an incoming INVITE."
        )

    def get_session(self, session_id: str) -> VoiceSession | None:
        state = self._session_states.get(session_id)
        return state.session if state is not None else None

    def list_sessions(self, room_id: str) -> list[VoiceSession]:
        return [st.session for st in self._session_states.values() if st.session.room_id == room_id]

    def get_codec_rate(self, session_id: str) -> int:
        """Return the negotiated codec sample rate for a session (8000 or 16000)."""
        state = self._session_states.get(session_id)
        return state.codec_rate if state is not None else 8000

    def _make_audio_handler(self, session: VoiceSession) -> Any:
        """Create an on_audio callback bound to *session*."""
        state = self._session_states[session.id]

        def _on_audio(pcm_data: bytes, timestamp: int) -> None:

            if self._audio_received_callback is None and not self._audio_subscribers:
                return
            frame = AudioFrame(
                data=pcm_data,
                sample_rate=state.codec_rate,
                channels=1,
                sample_width=2,
            )
            callbacks = tuple(self._audio_subscribers)
            if self._audio_received_callback is not None:
                callbacks = (self._audio_received_callback, *callbacks)
            for callback in callbacks:
                try:
                    callback(session, frame)
                except Exception:
                    logger.exception("SIP inbound audio callback failed for %s", session.id)

        return _on_audio

    def _active_state(self, session: VoiceSession) -> SIPSessionState | None:
        # A delayed audio callback can outlive its call and its public ID.
        state = self._session_states.get(session.id)
        return state if state is not None and state.session is session else None

    def send_dtmf(self, session: VoiceSession, digit: str, duration_ms: int = 160) -> None:
        if state := self._active_state(session):
            state.call_session.send_dtmf(digit, duration_ms)

    def send_audio_sync(self, session: VoiceSession, chunk: AudioChunk) -> None:
        """Synchronously send a single audio chunk via SIP/RTP."""
        state = self._active_state(session)
        if state is None or state.call_session is None:
            return
        sent = self._send_pcm_bytes(session, state.call_session, chunk.data)
        if sent:
            self._notify_sip_playback(session, sent, paced=False)

    def _ensure_pacer(self, session: VoiceSession) -> Any:
        """Return the existing pacer for *session*, or create one."""
        state = self._session_states[session.id]
        if state.pacer is not None:
            return state.pacer

        call_session = state.call_session

        sent_pcm = b""

        async def rtp_send(data: bytes) -> None:
            nonlocal sent_pcm
            sent_pcm = self._send_pcm_bytes(session, call_session, data)

        def on_audio(data: bytes, silence: bool) -> None:
            if sent_pcm:
                if not silence:
                    state.is_playing = True
                self._notify_sip_playback(session, sent_pcm, silence=silence)

        async def on_drain() -> None:
            generation = state.playback_generation
            try:
                # Finish a partial packet; padding is not assistant speech.
                if state.send_buffer and not pacer._interrupt_event.is_set():
                    valid = len(state.send_buffer)
                    padding = state.codec_rate // 50 * 2 - valid
                    final_pcm = self._send_pcm_bytes(session, call_session, b"\x00" * padding)
                    self._notify_sip_playback(session, final_pcm, played_bytes=valid)
                while generation == state.playback_generation:
                    remaining = state.playback_until - time.monotonic()
                    if remaining <= 0:
                        return
                    await asyncio.sleep(min(remaining, 0.02))
            except Exception:
                state.send_buffer.clear()
                raise
            finally:
                if generation == state.playback_generation:
                    state.is_playing = not pacer._queue.empty()
                    self._notify_sip_playback(session, b"", ended=True)

        pacer = OutboundAudioPacer(
            send_fn=rtp_send,
            sample_rate=state.codec_rate,
            prebuffer_ms=self._pacer_prebuffer_ms,
            jitter_headroom_ms=self._pacer_jitter_headroom_ms,
            fill_with_silence_when_idle=self._outbound_silence_fill,
            # A burst transfers the entire jitter buffer to the carrier.
            # Keep it here and bound the initial RTP lead by the headroom.
            pace_prebuffer=True,
        )
        pacer._set_playback_observer(on_audio, on_drain)
        state.pacer = pacer
        task = asyncio.get_running_loop().create_task(pacer.start(), name=f"sip_pacer_{session.id}")
        task.add_done_callback(log_task_exception)
        return pacer

    async def send_audio(
        self,
        session: VoiceSession,
        audio: bytes | AsyncIterator[AudioChunk],
    ) -> None:
        state = self._active_state(session)
        if state is None or state.call_session is None:
            logger.warning("send_audio: no call session for %s", session.id)
            return

        pacer = self._ensure_pacer(session)

        if isinstance(audio, bytes):
            state.is_playing = True
            pacer.push(audio)
        else:
            state.is_playing = True
            task = asyncio.create_task(self._feed_stream(session, pacer, audio))
            state.playback_task = task
            try:
                # A playback interrupt ends the stream quietly; the caller's own
                # cancellation propagates, even though _feed_stream swallows
                # the cancellation it relays.
                await _play_to_end(task)
            finally:
                if state.playback_task is task:
                    state.playback_task = None
                    state.is_playing = False

    def _send_pcm_bytes(self, session: VoiceSession, call_session: Any, pcm_data: bytes) -> bytes:
        """Send PCM16 as RTP packets and return the samples actually transmitted."""
        state = self._active_state(session)
        if state is None:
            return b""

        frame_bytes = state.codec_rate // 50 * 2
        buf = state.send_buffer
        buf.extend(pcm_data)
        sent = bytearray()
        while len(buf) >= frame_bytes:
            frame = bytes(buf[:frame_bytes])
            call_session.send_pcm(frame)
            sent.extend(frame)
            del buf[:frame_bytes]
        return bytes(sent)

    def _notify_sip_playback(
        self,
        session: VoiceSession,
        pcm: bytes,
        *,
        silence: bool = False,
        ended: bool = False,
        played_bytes: int | None = None,
        paced: bool = True,
    ) -> None:
        state = self._active_state(session)
        if state is None:
            return
        now = time.monotonic()
        if pcm and paced:
            state.playback_until = max(now, state.playback_until) + len(pcm) / (
                state.codec_rate * 2
            )
        frame = AudioFrame(
            data=pcm,
            sample_rate=state.codec_rate,
            metadata={
                "played_bytes": 0
                if silence
                else (len(pcm) if played_bytes is None else played_bytes),
                "playback_buffer_ms": max(0.0, (state.playback_until - now) * 1000)
                if paced
                else 0.0,
                "playback_ended": ended,
            },
        )
        for callback in tuple(self._audio_played_callbacks):
            try:
                callback(session, frame)
            except Exception:
                logger.exception("SIP playback callback failed for session %s", session.id)

    async def _feed_stream(
        self,
        session: VoiceSession,
        pacer: Any,
        chunks: AsyncIterator[AudioChunk],
    ) -> None:
        """Iterate TTS chunks, push to the session pacer, await flush."""
        try:
            chunk_count = 0
            total_bytes = 0
            max_gap_ms = 0.0
            t_start = time.monotonic()
            t_last = t_start

            async for chunk in chunks:
                state = self._active_state(session)
                if state is None or not state.is_playing:
                    break
                if chunk.data:
                    now = time.monotonic()
                    if chunk_count > 0:
                        gap_ms = (now - t_last) * 1000
                        if gap_ms > max_gap_ms:
                            max_gap_ms = gap_ms
                    t_last = now
                    chunk_count += 1
                    total_bytes += len(chunk.data)
                    pacer.push(chunk.data)

            dur = time.monotonic() - t_start
            state = self._active_state(session)
            codec_rate = state.codec_rate if state is not None else 8000
            audio_ms = total_bytes / (codec_rate * 2) * 1000
            logger.info(
                "TTS stream [%s]: %d chunks, %d bytes (%.0fms audio) in %.1fs, max_gap=%.0fms",
                session.id[:8],
                chunk_count,
                total_bytes,
                audio_ms,
                dur,
                max_gap_ms,
            )

            pacer.end_of_response()
            await pacer.wait_for_response_done()
        except asyncio.CancelledError:
            pass

    def end_of_response(self, session: VoiceSession) -> None:
        """Signal end of an AI response to the session pacer."""
        state = self._active_state(session)
        if state is not None:
            media = state.call_session
            media.transport.finish(media.handle)
            if state.pacer is not None:
                state.pacer.end_of_response()

    async def send_transcription(
        self, session: VoiceSession, text: str, role: str = "user"
    ) -> None:
        """Log transcription text (no UI channel in SIP mode)."""
        label = "User" if role == "user" else "Assistant"
        log_content(logger, logging.INFO, "[%s] transcription", label, content=text)

    async def cancel_audio(self, session: VoiceSession) -> bool:
        state = self._active_state(session)
        if state is None:
            return False
        media = state.call_session
        was_playing = self.is_playing(session)
        media.transport.interrupt(media.handle)
        state.playback_generation += 1
        state.playback_until = 0.0
        if state.pacer is not None:
            state.pacer.interrupt()
        self._notify_sip_playback(session, b"", ended=True)
        if was_playing:
            state.is_playing = False
            if state.playback_task is not None:
                state.playback_task.cancel()
                state.playback_task = None
            logger.info("Audio cancelled for session %s", session.id)
        state.send_buffer.clear()
        return was_playing

    async def wait_playback(self, session: VoiceSession) -> bool:
        """Wait through the latest EOR, including its final RTP packet's duration."""
        state = self._active_state(session)
        if state is None:
            return True
        if state.pacer is not None and not await state.pacer.wait_for_response_boundary():
            return False
        media = state.call_session
        return await media.transport.wait(media.handle)

    def is_playing(self, session: VoiceSession) -> bool:
        state = self._active_state(session)
        if state is None:
            return False
        media = state.call_session
        return state.is_playing or media.transport.playing(media.handle)

    async def disconnect(
        self, session: VoiceSession, *, cause: int | None = None, text: str | None = None
    ) -> None:
        await self._calls.disconnect(session, _format_q850_reason(cause, text))
