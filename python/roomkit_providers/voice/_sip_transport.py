"""SIP-based realtime audio transport.

Bridges a :class:`~roomkit_providers.voice.SIPVoiceBackend` to the
:class:`~roomkit.voice.VoiceBackend` interface so that incoming SIP calls can
be wired to a :class:`~roomkit.channels.realtime_voice.RealtimeVoiceChannel`
(e.g. Gemini Live, OpenAI Realtime).

Audio passes through without resampling — sample-rate conversion is
handled by :class:`RealtimeVoiceChannel` via its ``transport_sample_rate``
parameter.

"""

from __future__ import annotations

import asyncio
import json
import logging
from collections.abc import AsyncIterator, Callable
from typing import Any

from roomkit.voice import (
    AudioChunk,
    AudioFrame,
    AudioReceivedCallback,
    VoiceBackend,
    VoiceSession,
    VoiceSessionState,
)

from ._sip import SIPVoiceBackend
from ._support import (
    AudioPlayedCallback,
    TransportDisconnectCallback,
    log_task_exception,
    subscribe_callback,
)

logger = logging.getLogger("roomkit_providers.voice._sip_transport")


class SIPRealtimeTransport(VoiceBackend):
    """Audio transport bridging SIP calls to a realtime voice provider.

    Accepts a :class:`~roomkit_providers.voice.SIPVoiceBackend` and
    passes audio through without resampling.  Use
    ``RealtimeVoiceChannel(transport_sample_rate=...)`` for automatic
    sample-rate conversion.

    Playback callbacks report emitted RTP audio and an estimated drain
    boundary. The estimate accounts for the pacer's lead; the remote
    telephone's actual jitter buffer and speaker output are not observable.

    The ``connection`` argument to :meth:`accept` is the
    :class:`~roomkit.voice.base.VoiceSession` created by the SIP backend
    during INVITE handling.

    Args:
        backend: A started :class:`SIPVoiceBackend`.

    Example::

        backend = SIPVoiceBackend(...)
        transport = SIPRealtimeTransport(backend)

        realtime = RealtimeVoiceChannel(
            "realtime-voice",
            provider=gemini_provider,
            transport=transport,
            input_sample_rate=16000,
            output_sample_rate=24000,
            transport_sample_rate=8000,
        )
    """

    def __init__(self, backend: Any) -> None:
        self._backend = backend
        self._routes = (
            backend._calls.transport.realtime() if isinstance(backend, SIPVoiceBackend) else None
        )
        self._handles: dict[str, Any] = {}
        self._reader: asyncio.Task[None] | None = None
        self._lifecycle = asyncio.Lock()
        self._closed = False

        # Mapping: realtime_session_id -> VoiceSession (SIP session)
        self._voice_sessions: dict[str, Any] = {}
        # Mapping: realtime_session_id -> VoiceSession
        self._rt_sessions: dict[str, VoiceSession] = {}
        # Reverse mapping: voice_session_id -> realtime_session_id
        self._voice_to_rt: dict[str, str] = {}

        self._audio_callbacks: list[AudioReceivedCallback] = []
        self._playback_callbacks: list[AudioPlayedCallback] = []
        self._disconnect_callbacks: list[TransportDisconnectCallback] = []

        self._unsubscribers = [
            backend.on_client_disconnected(self._on_sip_disconnect),
        ]
        if self._routes is None:
            self._unsubscribers.append(backend.subscribe_audio_received(self._on_sip_audio))
        if self.supports_playback_callback:
            self._unsubscribers.append(backend.on_audio_played(self._on_sip_playback))

    @property
    def name(self) -> str:
        return "SIPRealtimeTransport"

    @property
    def supports_playback_callback(self) -> bool:
        return bool(getattr(self._backend, "supports_playback_callback", False))

    def _handle(self, session: VoiceSession) -> Any:
        if self._rt_sessions.get(session.id) is session:
            return self._handles.get(session.id)
        return None

    async def wait_playback(self, session: VoiceSession) -> bool:
        if self._routes is not None:
            handle = self._handle(session)
            return handle is None or await self._routes.wait(handle)
        voice_session = self._voice_sessions.get(session.id)
        if voice_session is None:
            return True
        return await self._backend.wait_playback(voice_session)

    def is_playing(self, session: VoiceSession) -> bool:
        if self._routes is not None:
            handle = self._handle(session)
            return handle is not None and self._routes.playing(handle)
        voice_session = self._voice_sessions.get(session.id)
        return voice_session is not None and self._backend.is_playing(voice_session)

    def on_audio_played(self, callback: AudioPlayedCallback) -> Callable[[], None]:
        return subscribe_callback(self._playback_callbacks, callback)

    def _on_sip_playback(self, voice_session: VoiceSession, frame: Any) -> None:
        rt_id = self._voice_to_rt.get(voice_session.id)
        session = self._rt_sessions.get(rt_id) if rt_id is not None else None
        if session is None or self._voice_sessions.get(session.id) is not voice_session:
            return
        for callback in tuple(self._playback_callbacks):
            try:
                result = callback(session, frame)
                if hasattr(result, "__await__"):
                    task = asyncio.get_running_loop().create_task(result)
                    task.add_done_callback(log_task_exception)
            except Exception:
                logger.exception("Error in SIP playback callback for session %s", session.id)

    async def accept(self, session: VoiceSession, connection: Any) -> None:
        """Accept a SIP call as a realtime session.

        Args:
            session: The :class:`VoiceSession` created by the channel.
            connection: The :class:`VoiceSession` from the SIP backend.
        """
        async with self._lifecycle:
            if self._closed:
                raise RuntimeError("SIP realtime transport is closed")
            if session.id in self._rt_sessions or connection.id in self._voice_to_rt:
                raise ValueError("SIP call or realtime session already bound")
            if self._routes is not None:
                await self._attach(session, connection)
            elif hasattr(self._backend, "get_codec_rate"):
                session.metadata["transport_sample_rate"] = self._backend.get_codec_rate(
                    connection.id
                )
            else:
                session.metadata["transport_sample_rate"] = 8000
            self._voice_sessions[session.id] = connection
            self._rt_sessions[session.id] = session
            self._voice_to_rt[connection.id] = session.id

    async def _attach(self, session: VoiceSession, connection: VoiceSession) -> None:
        media = self._backend._calls.find(connection)
        if media is None or session.state == VoiceSessionState.ENDED:
            raise ValueError("expected a live SIP call on this backend")
        ids = (session.id, session.room_id, session.participant_id, session.channel_id)
        opening = self._routes.accept(media.handle, ids)
        try:
            handle = await asyncio.shield(opening)
        except asyncio.CancelledError:
            await self._routes.disconnect(await opening)
            raise
        if self._backend._calls.find(connection) is not media or media.handle.ended():
            await self._routes.disconnect(handle)
            raise ValueError("SIP call ended during attachment")
        session.metadata["transport_sample_rate"] = json.loads(handle.describe())["metadata"][
            "transport_sample_rate"
        ]
        self._handles[session.id] = handle
        if self._reader is None:
            self._reader = asyncio.create_task(self._read(), name="roomkit-sip-realtime")

    async def _read(self) -> None:
        while (event := await self._routes.receive()) is not None:
            try:
                # Serialize publication with accept. A peer can send audio
                # while the binding is returning the new session handle.
                async with self._lifecycle:
                    sid = event.id()
                    handle = self._handles.get(sid)
                    if handle is None or not event.belongs(handle):
                        continue
                    session = self._rt_sessions[sid]
                    if event.kind() == "audio":
                        self._fire_audio_callbacks(session, event.data())
                    elif event.kind() == "played":
                        frame = AudioFrame(
                            data=event.data(),
                            sample_rate=session.metadata["transport_sample_rate"],
                            channels=1,
                            sample_width=2,
                            metadata=json.loads(event.playback()),
                        )
                        self._on_sip_playback(self._voice_sessions[sid], frame)
                    # The SIP listener reports both local and remote hangup.
            except Exception:
                logger.exception("SIP realtime notification failed")
            finally:
                del event

    async def send_audio(
        self, session: VoiceSession, audio: bytes | AsyncIterator[AudioChunk]
    ) -> None:
        """Delegate audio delivery to the SIP backend's session pacer."""
        if not isinstance(audio, bytes):
            return
        if self._routes is not None:
            if handle := self._handle(session):
                await self._routes.play(handle, audio)
            return
        voice_session = self._voice_sessions.get(session.id)
        # A SIP BYE can finish the leg while the realtime provider still
        # flushes its last audio and transcripts. Never reopen that media path.
        if voice_session is not None and voice_session.state != VoiceSessionState.ENDED:
            await self._backend.send_audio(voice_session, audio)

    async def send_message(self, session: VoiceSession, message: dict[str, Any]) -> None:
        """No-op — SIP has no metadata/signaling channel for JSON messages."""

    def end_of_response(self, session: VoiceSession) -> None:
        """Signal end of AI response to the backend pacer."""
        if self._routes is not None:
            if handle := self._handle(session):
                self._routes.finish(handle)
            return
        voice_session = self._voice_sessions.get(session.id)
        if voice_session is not None:
            self._backend.end_of_response(voice_session)

    def interrupt(self, session: VoiceSession) -> None:
        """Signal interruption — delegate to backend cancel_audio."""
        if self._routes is not None:
            if handle := self._handle(session):
                self._routes.interrupt(handle)
            return
        voice_session = self._voice_sessions.get(session.id)
        if voice_session is not None:
            task = asyncio.get_running_loop().create_task(self._backend.cancel_audio(voice_session))
            task.add_done_callback(log_task_exception)

    async def disconnect(self, session: VoiceSession) -> None:
        """Disconnect a realtime session (does not send SIP BYE)."""
        async with self._lifecycle:
            if self._rt_sessions.get(session.id) is session:
                if handle := self._forget(session):
                    await self._routes.disconnect(handle)

    def _forget(self, session: VoiceSession) -> Any:
        voice_session = self._voice_sessions.pop(session.id)
        self._rt_sessions.pop(session.id)
        self._voice_to_rt.pop(voice_session.id)
        return self._handles.pop(session.id, None)

    def on_audio_received(self, callback: AudioReceivedCallback) -> Callable[[], None]:
        return subscribe_callback(self._audio_callbacks, callback)

    def on_client_disconnected(self, callback: TransportDisconnectCallback) -> Callable[[], None]:
        return subscribe_callback(self._disconnect_callbacks, callback)

    def set_trace_emitter(self, emitter: Any) -> None:
        """Forward trace emitter to the underlying SIP backend."""
        if hasattr(self._backend, "set_trace_emitter"):
            self._backend.set_trace_emitter(emitter)

    async def close(self) -> None:
        """Disconnect owned sessions and detach from the shared SIP listener."""
        async with self._lifecycle:
            self._closed = True
            for unsubscribe in self._unsubscribers:
                if unsubscribe is not None:
                    unsubscribe()
            self._unsubscribers.clear()
            for session in list(self._rt_sessions.values()):
                self._forget(session)
            if self._reader is not None:
                self._reader.cancel()
                await asyncio.gather(self._reader, return_exceptions=True)
                self._reader = None
            if self._routes is not None:
                await self._routes.close()

    # -- Internal --

    def _on_sip_audio(self, voice_session: Any, frame: Any) -> None:
        """Forward audio only for sessions owned by this adapter."""
        rt_session_id = self._voice_to_rt.get(voice_session.id)
        if rt_session_id is None:
            return
        rt_session = self._rt_sessions.get(rt_session_id)
        if rt_session is None:
            return

        if frame.data:
            self._fire_audio_callbacks(rt_session, frame.data)

    def _on_sip_disconnect(self, voice_session: Any) -> None:
        """Translate SIP backend disconnect to realtime session disconnect."""
        rt_session_id = self._voice_to_rt.get(voice_session.id)
        if rt_session_id is None:
            return
        rt_session = self._rt_sessions.get(rt_session_id)
        if rt_session is not None and self._voice_sessions.get(rt_session.id) is voice_session:
            self._forget(rt_session)
            logger.info(
                "SIP disconnect → realtime session %s (SIP %s)",
                rt_session.id,
                voice_session.id,
            )
            self._fire_disconnect_callbacks(rt_session)

    def _fire_audio_callbacks(self, session: VoiceSession, audio: bytes) -> None:
        """Fire all registered audio callbacks (sync)."""
        for cb in tuple(self._audio_callbacks):
            try:
                result = cb(session, audio)
                if hasattr(result, "__await__"):
                    try:
                        loop = asyncio.get_running_loop()
                    except RuntimeError:
                        pass
                    else:
                        task = loop.create_task(result)
                        task.add_done_callback(log_task_exception)
            except Exception:
                logger.exception("Error in audio callback for session %s", session.id)

    def _fire_disconnect_callbacks(self, session: VoiceSession) -> None:
        """Fire all registered disconnect callbacks."""
        for cb in tuple(self._disconnect_callbacks):
            try:
                result = cb(session)
                if hasattr(result, "__await__"):
                    try:
                        loop = asyncio.get_running_loop()
                    except RuntimeError:
                        pass
                    else:
                        task = loop.create_task(result)
                        task.add_done_callback(log_task_exception)
            except Exception:
                logger.exception("Error in disconnect callback for session %s", session.id)
