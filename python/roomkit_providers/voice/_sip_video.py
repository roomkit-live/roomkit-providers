"""SIP audio+video backend using aiosipua + aiortp.

Extends :class:`SIPVoiceBackend` with video transport.  When a SIP
INVITE contains an ``m=video`` line the backend negotiates both audio
and video codecs, creates parallel RTP sessions, and serves the call's
video through its ``video`` facet (RFC §12.8.3).

Requires ``aiosipua[rtp]``::

    pip install roomkit-providers[sip]

Usage::

    from roomkit_providers.voice import SIPVideoBackend

    backend = SIPVideoBackend(
        local_sip_addr=("0.0.0.0", 5060),
        local_rtp_ip="10.0.0.5",
    )
"""

from __future__ import annotations

import asyncio
import contextlib
import logging
from collections.abc import AsyncIterator, Callable
from typing import Any

from roomkit.video import (
    AudioVideoBackend,
    CallVideoBackend,
    VideoChunk,
    VideoFrame,
    VideoSession,
    VideoSessionState,
)
from roomkit.voice import VoiceSession

from roomkit_providers.voice._annexb import nal_units
from roomkit_providers.voice._sip import SIPVoiceBackend
from roomkit_providers.voice._sip_calling import _CallSetup
from roomkit_providers.voice._sip_types import is_usable_rtp_address

logger = logging.getLogger("roomkit.video.sip")


def _place_video_media(answer: Any, video_media: Any) -> None:
    """Put the negotiated video m-line in the answer, in the offer's order.

    aiosipua answers audio with the offer's video line refused (port 0) so
    the answer mirrors the offer (RFC 3264 §6): the negotiated line replaces
    that stub. An answer without one (older aiosipua) gets it appended.
    """
    for index, media in enumerate(answer.media):
        if media.media == "video":
            answer.media[index] = video_media
            return
    answer.media.append(video_media)


def _import_video_bridge() -> Any:
    """Import aiosipua.video_bridge for VideoCallSession."""
    try:
        from aiosipua import video_bridge

        return video_bridge
    except ImportError as exc:
        raise ImportError(
            "aiosipua[rtp] is required for SIPVideoBackend. "
            "Install with: pip install roomkit-providers[sip]"
        ) from exc


class SIPVideoBackend(SIPVoiceBackend, AudioVideoBackend):
    """SIP backend with audio + video support.

    Audio-only calls (no ``m=video`` in INVITE) are handled by the
    parent :class:`SIPVoiceBackend`.  Calls with video get parallel
    audio and video RTP sessions; their video is served by :attr:`video`.
    ``on_session_ready`` and ``on_client_disconnected`` report every call.

    Args:
        supported_video_codecs: Video codec names to accept
            (default ``["H264"]``).
        **kwargs: Forwarded to :class:`SIPVoiceBackend`.
    """

    def __init__(
        self,
        *,
        supported_video_codecs: list[str] | None = None,
        **kwargs: Any,
    ) -> None:
        super().__init__(**kwargs)
        self._supported_video_codecs = supported_video_codecs or ["H264"]
        self._video_bridge = _import_video_bridge()

        # Video state (keyed by voice session ID)
        self._video_call_sessions: dict[str, Any] = {}
        self._combined_answers: dict[str, Any] = {}
        self._video_rtp_ports: dict[str, int] = {}
        self._frame_sequences: dict[str, int] = {}
        self._video = _SIPVideo(self)

        # Event loop reference (set during start())
        self._loop: asyncio.AbstractEventLoop | None = None

    @property
    def name(self) -> str:
        return "SIP-AV"

    @property
    def video(self) -> _SIPVideo:
        """The video of the calls that negotiated it."""
        return self._video

    async def start(self) -> None:
        """Start SIP listener and capture the event loop reference."""
        self._loop = asyncio.get_running_loop()
        await super().start()

    async def connect(
        self,
        room_id: str,
        participant_id: str,
        channel_id: str,
        *,
        metadata: dict[str, Any] | None = None,
    ) -> VoiceSession:
        """Return the answered call named by ``metadata["session_id"]``, its
        video following it to the room and the channel."""
        session = await super().connect(room_id, participant_id, channel_id, metadata=metadata)
        track = self._video.get_session(session.id)
        if track is not None:
            track.room_id, track.channel_id = room_id, channel_id
        return session

    # -------------------------------------------------------------------------
    # INVITE handling
    # -------------------------------------------------------------------------

    async def _setup_inbound_call(self, call: Any, session_id: str) -> None:
        """The voice backend has authorized the INVITE and reserved the session ID."""
        if call.sdp_offer is None or call.sdp_offer.video is None:
            await super()._setup_inbound_call(call, session_id)
            return
        if len(self._available_ports) < 2:
            call.reject(503, "Service Unavailable")
            return

        async with self._call_setup(call) as setup:
            setup.session_id = session_id
            bind_ip = self._resolve_local_ip(call.source_addr)
            audio = self._negotiate_inbound_audio(call, setup.rtp_port, bind_ip)
            if audio is None:
                return
            setup.media = audio
            video = self._negotiate_video(call, session_id, bind_ip, audio.sdp_answer)
            call.ringing()
            call.accept(audio.sdp_answer)
            setup.answered = True
            try:
                await audio.start()
                if video is not None:
                    await video.start()
            except Exception:
                logger.exception("RTP startup failed for A/V call %s", call.call_id)
                return
            if self._closing:
                raise asyncio.CancelledError("SIP backend closed during RTP startup")

            self._publish_av_call(call, session_id, setup.rtp_port, audio, video)
            setup.committed = True

    def _negotiate_video(self, call: Any, session_id: str, bind_ip: str, answer: Any) -> Any:
        port = self._allocate_rtp_port()
        try:
            video = self._video_bridge.VideoCallSession(
                local_ip=bind_ip,
                rtp_port=port,
                offer=call.sdp_offer,
                advertised_ip=self._advertised_ip,
                supported_video_codecs=self._supported_video_codecs,
                session_name=self._server_name,
                symmetric_rtp=self._symmetric_rtp,
            )
        except Exception:
            self._release_rtp_port(port)
            logger.warning("Video negotiation failed, audio-only: call_id=%s", call.call_id)
            return None

        # Register ownership before accepting the call or awaiting media startup.
        self._video_rtp_ports[session_id] = port
        self._video_call_sessions[session_id] = video
        if video.sdp_answer.video is not None:
            _place_video_media(answer, video.sdp_answer.video)
        return video

    async def _rollback_call_setup(self, setup: _CallSetup) -> None:
        # Close the socket before the parent's cleanup returns its port to the pool.
        try:
            if setup.session_id is not None:
                video = self._video_call_sessions.pop(setup.session_id, None)
                if video is not None:
                    with contextlib.suppress(Exception):
                        await video.close()
        finally:
            await super()._rollback_call_setup(setup)

    def _publish_av_call(
        self,
        call: Any,
        session_id: str,
        audio_rtp_port: int,
        call_session: Any,
        video_call_session: Any,
    ) -> None:
        state = self._register_inbound_audio(call, session_id, audio_rtp_port, call_session)
        session = state.session
        session.metadata["has_video"] = video_call_session is not None
        if video_call_session is not None:
            self._combined_answers[session.id] = call_session.sdp_answer
            self._attach_inbound_video(session, video_call_session)
        self._apply_pending_reinvite(state)

        logger.info(
            "SIP A/V call accepted: session=%s, room=%s, video=%s",
            session.id,
            session.room_id,
            video_call_session is not None,
        )

        if self._on_call_callback is not None:
            self._on_call_callback(session)
        for cb in self._session_ready_callbacks:
            cb(session)
        # The video path is live with the audio: both RTP sessions started.
        if video_call_session is not None:
            self._video._ready(session.id)

    def _attach_inbound_video(self, session: VoiceSession, video_call_session: Any) -> None:
        self._frame_sequences[session.id] = 0

        # Determine negotiated video codec name from SDP answer
        video_codec = "h264"
        video_answer = video_call_session.sdp_answer.video
        if video_answer is not None:
            for c in getattr(video_answer, "codecs", []):
                if c.payload_type == video_call_session.chosen_payload_type:
                    video_codec = c.encoding_name.lower()
                    break

        video_session = VideoSession(
            id=session.id,
            room_id=session.room_id,
            participant_id=session.participant_id,
            channel_id="voice",
            state=VideoSessionState.ACTIVE,
            metadata={
                "backend": "sip-av",
                "call_id": session.metadata["call_id"],
                "video_codec": video_codec,
            },
        )
        self._video._add(video_session)
        video_call_session.on_frame = self._make_video_handler(
            session.id,
            video_codec,
        )

    # -------------------------------------------------------------------------
    # re-INVITE override
    # -------------------------------------------------------------------------

    def _handle_reinvite(self, call: Any) -> None:
        session_id = self._call_to_session.get(call.call_id)
        if session_id is None or session_id not in self._combined_answers:
            # Audio-only session — delegate to parent
            super()._handle_reinvite(call)
            return

        state = self._session_states.get(session_id)
        if state is None or state.call_session is None:
            super()._handle_reinvite(call)
            return

        # Accept with combined A/V answer
        call.accept(self._combined_answers[session_id])

        if call.sdp_offer is not None:
            # Update audio RTP address
            rtp_addr = call.sdp_offer.rtp_address
            if (
                rtp_addr is not None
                and rtp_addr != state.call_session.remote_addr
                and is_usable_rtp_address(rtp_addr)
            ):
                state.call_session.update_remote(rtp_addr)

            # Update video RTP address
            video_rtp_addr = call.sdp_offer.video_rtp_address
            vcs = self._video_call_sessions.get(session_id)
            if (
                video_rtp_addr is not None
                and vcs is not None
                and video_rtp_addr != vcs.remote_addr
                and is_usable_rtp_address(video_rtp_addr)
            ):
                vcs.update_remote(video_rtp_addr)

        logger.info("re-INVITE (A/V) accepted: session=%s", session_id)

    # -------------------------------------------------------------------------
    # Cleanup
    # -------------------------------------------------------------------------

    def _cleanup_session(self, session_id: str) -> None:
        vcs = self._video_call_sessions.pop(session_id, None)
        if vcs is not None:
            stats = vcs.stats
            logger.info(
                "Video RTP stats for session %s: %s",
                session_id[:8],
                stats,
            )
            loop = self._loop
            if loop is None:
                try:
                    loop = asyncio.get_running_loop()
                except RuntimeError:
                    logger.warning("Video session close skipped — no event loop")
            if loop is not None:
                task = loop.create_task(vcs.close(), name=f"sip_video_close:{session_id}")
                task.add_done_callback(self._log_task_exception)

        video_rtp_port = self._video_rtp_ports.pop(session_id, None)
        if video_rtp_port is not None:
            self._release_rtp_port(video_rtp_port)

        self._video._ended(session_id)
        self._combined_answers.pop(session_id, None)
        frame_count = self._frame_sequences.pop(session_id, None)
        if frame_count is not None and frame_count == 0:
            logger.warning(
                "No video frames received for session %s — remote may not be sending video RTP",
                session_id[:8],
            )

        super()._cleanup_session(session_id)

    # -------------------------------------------------------------------------
    # Inbound video
    # -------------------------------------------------------------------------

    def _make_video_handler(
        self,
        session_id: str,
        codec: str = "h264",
    ) -> Callable[..., None]:
        frame_count = 0

        def _on_frame(nal_data: bytes, timestamp: int, is_keyframe: bool) -> None:
            nonlocal frame_count
            frame_count += 1
            if frame_count == 1:
                logger.info(
                    "First video frame received: session=%s, codec=%s, %d bytes, keyframe=%s",
                    session_id[:8],
                    codec,
                    len(nal_data),
                    is_keyframe,
                )
            if not self._video._has_consumers() or self._video.get_session(session_id) is None:
                return
            seq = self._frame_sequences.get(session_id, 0)
            self._frame_sequences[session_id] = seq + 1
            frame = VideoFrame(
                data=nal_data,
                codec=codec,
                timestamp_ms=timestamp / 90.0,
                keyframe=is_keyframe,
                sequence=seq,
            )
            try:
                self._video._deliver(session_id, frame)
            except Exception:
                logger.exception(
                    "Error in video callback: session=%s, seq=%d",
                    session_id[:8],
                    seq,
                )

        return _on_frame


class _SIPVideo(CallVideoBackend):
    """The video of a :class:`SIPVideoBackend`'s calls, over their video RTP."""

    _owner: SIPVideoBackend

    async def send_video(
        self,
        session: VideoSession,
        video: bytes | AsyncIterator[VideoChunk],
    ) -> None:
        vcs = self._owner._video_call_sessions.get(session.id)
        if vcs is None:
            logger.warning("send_video: no video session for %s", session.id)
            return

        # One chunk is one frame: its NAL units go out together, so only the
        # frame's last RTP packet carries the marker bit.
        if isinstance(video, bytes):
            vcs.send_frame(nal_units(video), 0)
        else:
            async for chunk in video:
                ts = int((chunk.timestamp_ms or 0) * 90)
                vcs.send_frame(nal_units(chunk.data), ts, chunk.keyframe)

    def send_video_sync(self, session: VideoSession, frame: VideoFrame) -> None:
        """Schedule a video frame for sending via SIP/RTP.

        Called on the event loop thread: by the video bridge from the inbound
        RTP callback chain (datagram_received → on_frame → bridge.forward →
        here), and by an audio/video channel for its avatar's frames.  Uses
        ``call_soon`` to defer the actual send to the next event-loop
        iteration — this lets audio packets and RTCP feedback (including PLI
        responses) process between inbound and outbound video, preventing
        event loop starvation at high frame rates.  *frame* holds one encoded
        frame: a single NAL unit, or several in Annex B form.
        """
        vcs = self._owner._video_call_sessions.get(session.id)
        if vcs is None:
            logger.debug("send_video_sync: no VCS for session %s", session.id[:8])
            return
        ts = int((frame.timestamp_ms or 0) * 90) & 0xFFFFFFFF  # ms → 90kHz RTP clock
        data = nal_units(frame.data)
        is_key = frame.keyframe
        loop = self._owner._loop
        if loop is not None and loop.is_running():
            loop.call_soon(vcs.send_frame, data, ts, is_key)
        else:
            try:
                vcs.send_frame(data, ts, is_key)
            except Exception:
                logger.exception(
                    "send_video_sync: send_frame failed for session %s",
                    session.id[:8],
                )

    def request_keyframe(self, session: VideoSession) -> None:
        """Send a PLI (Picture Loss Indication) to the remote endpoint.

        Requests the remote encoder to produce a keyframe so a new
        bridge participant's decoder can start immediately.
        """
        vcs = self._owner._video_call_sessions.get(session.id)
        if vcs is None:
            return
        try:
            vcs.request_keyframe()
            logger.info("PLI sent: session=%s", session.id[:8])
        except Exception:
            logger.debug("Failed to send PLI for session %s", session.id[:8], exc_info=True)

    def set_video_passthrough(self, session_id: str, enabled: bool = True) -> None:
        """Enable passthrough mode on the underlying video RTP session.

        In passthrough mode the awaiting-keyframe gate is disabled so
        every assembled frame is delivered regardless of keyframe status.
        """
        vcs = self._owner._video_call_sessions.get(session_id)
        if vcs is None:
            return
        rtp_session = getattr(vcs, "video_session", None) or getattr(vcs, "_session", None)
        if rtp_session is not None and hasattr(rtp_session, "set_passthrough"):
            rtp_session.set_passthrough(enabled)
            logger.info(
                "Video passthrough %s: session=%s",
                "enabled" if enabled else "disabled",
                session_id[:8],
            )
