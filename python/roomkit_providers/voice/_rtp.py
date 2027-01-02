"""RTP voice calls on the native media engine."""

from __future__ import annotations

import asyncio
import json
import logging
from collections.abc import AsyncIterator, Callable
from contextlib import AsyncExitStack
from typing import Any

from roomkit.voice import (
    AudioChunk,
    AudioFrame,
    AudioReceivedCallback,
    BargeInCallback,
    DTMFEvent,
    PlaybackErrors,
    SessionReadyCallback,
    VoiceBackend,
    VoiceCapability,
    VoiceSession,
)

from ._call_media import Calls, Media
from ._support import _play_to_end, log_content

logger = logging.getLogger("roomkit.voice.rtp")

# Type alias for DTMF callbacks fired by this backend
DTMFReceivedCallback = Callable[["VoiceSession", DTMFEvent], Any]


_G722 = 9


async def _lease(stack: AsyncExitStack, allocator: Any) -> int | None:
    if allocator is None or isinstance(allocator, tuple):
        return None
    port, control = await allocator.allocate()
    stack.push_async_callback(allocator.release, port)
    if not 0 < port < 65535 or port % 2 or control != port + 1:
        raise ValueError("expected an even RTP port and adjacent RTCP port")
    return port


class RTPVoiceBackend(VoiceBackend):
    """VoiceBackend that sends and receives audio over RTP.

    Each call binds one native RTP/RTCP pair. Incoming media is decoded
    to PCM and telephone events are delivered to DTMF callbacks.

    Args:
        local_addr: ``(host, port)`` to bind RTP.  Use port ``0`` for
            OS-assigned.
        remote_addr: ``(host, port)`` to send RTP to.  May be ``None``
            if supplied per-session via ``metadata["remote_addr"]`` in
            :meth:`connect`.
        payload_type: RTP payload type number (default ``0`` = PCMU).
        clock_rate: RTP clock in Hz (default ``8000``). G.722 uses payload type 9
            with an 8000 Hz clock and 16000 Hz PCM.
        dtmf_payload_type: RTP payload type for RFC 4733 DTMF events
            (default ``101``).
        rtcp_interval: Seconds between RTCP sender reports.
    """

    _video_options: dict[str, Any] = {}
    _video_port_allocator: Any = None

    def __init__(
        self,
        *,
        local_addr: tuple[str, int] = ("0.0.0.0", 0),  # nosec B104
        remote_addr: tuple[str, int] | None = None,
        payload_type: int = 0,
        clock_rate: int = 8000,
        dtmf_payload_type: int = 101,
        rtcp_interval: float = 5.0,
        port_allocator: Any | None = None,
    ) -> None:

        self._local_addr = local_addr
        self._remote_addr = remote_addr
        self._payload_type = payload_type
        if payload_type == _G722 and clock_rate != 8000:
            raise ValueError("G.722 requires an 8000 Hz RTP clock")
        self._clock_rate = clock_rate
        self._sample_rate = 16000 if payload_type == _G722 else clock_rate
        self._dtmf_payload_type = dtmf_payload_type
        self._rtcp_interval = rtcp_interval
        self._port_allocator = port_allocator

        # Callback registrations
        self._audio_received_callback: AudioReceivedCallback | None = None
        self._barge_in_callbacks: list[BargeInCallback] = []
        self._dtmf_callbacks: list[DTMFReceivedCallback] = []
        self._session_ready_callbacks: list[SessionReadyCallback] = []

        # Session tracking
        self._sessions: dict[str, VoiceSession] = {}

        # Playback tracking for interruption support
        self._playing_sessions: set[str] = set()
        self._playback_tasks: dict[str, asyncio.Task[None]] = {}

        self._leases: dict[str, AsyncExitStack] = {}
        self._disconnect_callbacks: list[Callable[..., Any]] = []
        self._calls = Calls(
            self,
            "rtp" if self._video_options else "rtp_voice",
            dict(
                local_addr=self._local_addr,
                remote_addr=self._remote_addr,
                payload_type=self._payload_type,
                clock_rate=self._clock_rate,
                dtmf_payload_type=self._dtmf_payload_type,
                rtcp_interval=self._rtcp_interval,
                port_allocator=self._port_allocator
                if isinstance(self._port_allocator, tuple)
                else None,
                **self._video_options,
            ),
        )
        self._lifecycle = asyncio.Lock()

    @property
    def name(self) -> str:
        return "RTP"

    @property
    def capabilities(self) -> VoiceCapability:
        return VoiceCapability.DTMF_SIGNALING | VoiceCapability.INTERRUPTION

    # -------------------------------------------------------------------------
    # Session lifecycle
    # -------------------------------------------------------------------------

    async def connect(
        self,
        room_id: str,
        participant_id: str,
        channel_id: str,
        *,
        metadata: dict[str, Any] | None = None,
    ) -> VoiceSession:
        data = dict(metadata or {})
        addresses = {
            "remote_addr": data.pop("remote_addr", None) or self._remote_addr,
        }
        if self._video_options:
            addresses["video_remote_addr"] = (
                data.pop("video_remote_addr", None) or self._video_options["video_remote_addr"]
            )
        for key, addr in addresses.items():
            if not addr:
                raise ValueError(f"{key} must be provided to the constructor or in metadata")
        async with self._lifecycle, AsyncExitStack() as leases:
            if self._calls.closing:
                raise RuntimeError("RTP backend closed")
            ports = (
                await _lease(leases, self._port_allocator),
                await _lease(leases, self._video_port_allocator),
            )
            opening = self._calls.transport.connect(
                room_id, participant_id, channel_id, json.dumps(addresses), ports
            )
            try:
                handle = await asyncio.shield(opening)
            except asyncio.CancelledError:
                if handle := await opening:
                    await self._calls.transport.disconnect(handle)
                raise
            self._calls.start()
            try:
                session = self._calls.publish(handle, data)
            except Exception:
                await self._calls.transport.disconnect(handle)
                raise
            self._leases[session.id] = leases.pop_all()
            return session

    def _attach_media(self, media: Media) -> None:
        self._sessions[media.session.id] = media.session

    def _detach_media(self, session: VoiceSession) -> None:
        self._sessions.pop(session.id, None)
        self._playing_sessions.discard(session.id)
        if task := self._playback_tasks.pop(session.id, None):
            task.cancel()

    def send_dtmf(self, session: VoiceSession, digit: str, duration_ms: int = 160) -> None:
        if media := self._calls.find(session):
            media.send_dtmf(digit, duration_ms)

    async def disconnect(self, session: VoiceSession) -> None:
        async with self._lifecycle:
            if self._calls.find(session) is None:
                return
            async with self._leases.pop(session.id):
                await self._calls.disconnect(session)

    async def close(self) -> None:
        async with self._lifecycle, AsyncExitStack() as leases:
            for stack in self._leases.values():
                leases.push_async_callback(stack.aclose)
            self._leases.clear()
            await self._calls.close()

    def get_session(self, session_id: str) -> VoiceSession | None:
        return self._sessions.get(session_id)

    def list_sessions(self, room_id: str) -> list[VoiceSession]:
        return [s for s in self._sessions.values() if s.room_id == room_id]

    def _make_audio_handler(self, session: VoiceSession) -> Any:  # Callable[[bytes, int], None]
        """Create an on_audio callback bound to *session*."""

        def _on_audio(pcm_data: bytes, timestamp: int) -> None:
            if self._audio_received_callback is None:
                return
            frame = AudioFrame(
                data=pcm_data,
                sample_rate=self._sample_rate,
                channels=1,
                sample_width=2,
            )
            self._audio_received_callback(session, frame)

        return _on_audio

    def send_audio_sync(self, session: VoiceSession, chunk: AudioChunk) -> None:
        """Synchronously send a single audio chunk via RTP.

        Used by the audio bridge for low-latency frame forwarding.
        """
        media = self._calls.find(session)
        if media is None:
            return
        self._send_pcm_bytes(media, chunk.data)

    async def send_audio(
        self,
        session: VoiceSession,
        audio: bytes | AsyncIterator[AudioChunk],
    ) -> None:
        media = self._calls.find(session)
        if media is None:
            logger.warning("send_audio: no RTP session for %s", session.id)
            return

        self._playing_sessions.add(session.id)
        try:
            with PlaybackErrors(logger, "Error sending audio for session %s", session.id) as play:
                if isinstance(audio, bytes):
                    await media.transport.play(media.handle, audio)
                else:
                    await self._send_pcm_stream(session, media, play.watch(audio))
        finally:
            self._playing_sessions.discard(session.id)

    def _send_pcm_bytes(self, media: Media, pcm_data: bytes) -> None:
        """Send a complete PCM-16 LE buffer as RTP packets."""
        samples_per_frame = self._sample_rate // 50  # 20ms frames
        bytes_per_frame = samples_per_frame * 2  # 16-bit samples

        offset = 0
        while offset < len(pcm_data):
            chunk = pcm_data[offset : offset + bytes_per_frame]
            media.send_pcm(chunk)
            offset += bytes_per_frame

    async def _send_pcm_stream(
        self,
        session: VoiceSession,
        media: Media,
        chunks: AsyncIterator[AudioChunk],
    ) -> None:
        """Stream AudioChunks as RTP packets."""
        samples_per_frame = self._sample_rate // 50  # 20ms frames
        bytes_per_frame = samples_per_frame * 2

        async def _run() -> None:
            buf = bytearray()
            async for chunk in chunks:
                if session.id not in self._playing_sessions:
                    return
                if chunk.data:
                    buf.extend(chunk.data)
                while len(buf) >= bytes_per_frame:
                    frame_data = bytes(buf[:bytes_per_frame])
                    del buf[:bytes_per_frame]
                    media.send_pcm(frame_data)

            # Pad and flush remaining partial frame
            if buf and session.id in self._playing_sessions:
                if len(buf) < bytes_per_frame:
                    buf.extend(b"\x00" * (bytes_per_frame - len(buf)))
                media.send_pcm(bytes(buf[:bytes_per_frame]))

        task = asyncio.create_task(_run())
        self._playback_tasks[session.id] = task
        try:
            # A playback interrupt ends the stream quietly; the caller's own
            # cancellation propagates.
            await _play_to_end(task)
        finally:
            self._playback_tasks.pop(session.id, None)

    async def send_transcription(
        self, session: VoiceSession, text: str, role: str = "user"
    ) -> None:
        """Log transcription text (no UI channel in RTP mode)."""
        label = "User" if role == "user" else "Assistant"
        log_content(logger, logging.INFO, "[%s] transcription", label, content=text)

    # -------------------------------------------------------------------------
    # Callbacks
    # -------------------------------------------------------------------------

    def on_audio_received(self, callback: AudioReceivedCallback) -> None:
        self._audio_received_callback = callback

    def on_session_ready(self, callback: SessionReadyCallback) -> None:
        self._session_ready_callbacks.append(callback)

    def on_barge_in(self, callback: BargeInCallback) -> None:
        self._barge_in_callbacks.append(callback)

    def on_dtmf_received(self, callback: DTMFReceivedCallback) -> None:
        """Register a callback for inbound DTMF digits (RFC 4733).

        Args:
            callback: Function called with ``(session, dtmf_event)``.
        """
        self._dtmf_callbacks.append(callback)

    async def cancel_audio(self, session: VoiceSession) -> bool:
        media = self._calls.find(session)
        if media is None:
            return False
        media.transport.interrupt(media.handle)
        was_playing = session.id in self._playing_sessions
        if was_playing:
            self._playing_sessions.discard(session.id)
            task = self._playback_tasks.pop(session.id, None)
            if task is not None:
                task.cancel()
            logger.info("Audio cancelled for session %s", session.id)
        return was_playing

    def is_playing(self, session: VoiceSession) -> bool:
        return self._calls.find(session) is not None and session.id in self._playing_sessions
