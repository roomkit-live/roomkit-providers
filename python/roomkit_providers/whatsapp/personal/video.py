"""Opt-in direct WhatsApp video on the same line as RoomKit voice."""

from __future__ import annotations

import logging
import time
from collections.abc import AsyncIterator, Callable

from roomkit.video.backends.av import AudioVideoBackend, CallVideoBackend
from roomkit.video.base import VideoChunk, VideoSession, VideoSessionState
from roomkit.video.video_frame import VideoFrame
from roomkit.voice import VoiceSession

from ..._native import _WhatsAppSession as Session
from .device import WhatsAppDevice
from .voice import WhatsAppVoiceBackend

logger = logging.getLogger(__name__)
_START = b"\x00\x00\x00\x01"
_MASK = (1 << 32) - 1


class WhatsAppVideoBackend(WhatsAppVoiceBackend, AudioVideoBackend):
    """A single direct call. Poll for audio or video and authorize before answering.

    Check incoming_video after poll_incoming(). For an outgoing video call,
    explicitly pass video=True to dial(). Audio-only calls have no video session.
    """

    def __init__(
        self, device: WhatsAppDevice, *, can_dial: Callable[[], bool] | None = None
    ) -> None:
        super().__init__(device, can_dial=can_dial)
        self._video = _CallVideo(self)

    @property
    def incoming_video(self) -> bool:
        """Whether the last unconsumed offer requested video."""
        return self._offer is not None and self._offer[3]

    @property
    def video(self) -> _CallVideo:
        """The H.264 path, with the same session ID and lifecycle as the voice call."""
        return self._video


class _CallVideo(CallVideoBackend):
    def __init__(self, owner: WhatsAppVideoBackend) -> None:
        super().__init__(owner)
        self._client: Session | None = None
        self._session: VideoSession | None = None
        self._sequence = 0
        self._keyframe: Callable[[VideoSession], None] | None = None
        self.dropped_frames = 0

    def start_call(self, call: VoiceSession, client: Session) -> None:
        self._client = client
        self._session = VideoSession(
            id=call.id,
            room_id=call.room_id,
            participant_id=call.participant_id,
            channel_id=call.channel_id,
            state=VideoSessionState.ACTIVE,
            metadata={"codec": "h264", "clock_rate": 90000, "backend": self._owner.name},
        )
        self._started(self._session)

    def end_call(self, session_id: str) -> None:
        self._client = None
        self._session = None
        self._ended(session_id)

    def on_keyframe_requested(self, callback: Callable[[VideoSession], None]) -> None:
        """Notify a local encoder or upstream bridge that an IDR picture is needed."""
        self._keyframe = callback

    def request_keyframe(self, session: VideoSession) -> None:
        """Ask the remote camera for a fresh picture."""
        if self._session is session and self._client is not None:
            self._client.request_video_keyframe()

    def poll(self) -> None:
        """Drain a limited number of pictures per turn so audio keeps its cadence."""
        client, session = self._client, self._session
        if client is None or session is None:
            return
        if self._keyframe is not None and client.take_video_keyframe_request():
            try:
                self._keyframe(session)
            except Exception:
                logger.exception("WhatsApp keyframe callback failed")
        for _ in range(2):
            frame = client.read_video()
            if frame is None:
                break
            if not self._has_consumers():
                continue
            data, keyframe, orientation, timestamp = frame
            picture = VideoFrame(
                data=data,
                codec="h264",
                timestamp_ms=timestamp / 90,
                keyframe=keyframe,
                sequence=self._sequence,
                metadata={"orientation": orientation, "rtp_timestamp": timestamp},
            )
            self._sequence += 1
            try:
                self._deliver(session.id, picture)
            except Exception:
                # A faulty camera consumer must not bring down the voice call.
                logger.exception("WhatsApp video callback failed")

    def _send(
        self,
        session: VideoSession,
        data: bytes,
        codec: str,
        timestamp_ms: float | None,
        orientation: int = 0,
    ) -> None:
        client = self._client
        if client is None or session is not self._session:
            return
        if codec != "h264" or not data:
            raise ValueError("Expected a non-empty H.264 frame")
        if not 0 <= orientation <= 3:
            raise ValueError("Expected orientation in quarter turns from 0 to 3")
        # RoomKit can hand us one bare NAL. WhatsApp always wants Annex B.
        if not data.startswith((_START, b"\x00\x00\x01")):
            data = _START + data
        ticks = (
            time.monotonic_ns() * 9 // 100_000 if timestamp_ms is None else round(timestamp_ms * 90)
        )
        if not client.write_video(data, ticks & _MASK, orientation):
            self.dropped_frames += 1

    def send_video_sync(self, session: VideoSession, frame: VideoFrame) -> None:
        """Forward one encoded frame without waiting on the network or the event loop."""
        self._send(
            session,
            frame.data,
            frame.codec,
            frame.timestamp_ms,
            frame.metadata.get("orientation", 0),
        )

    async def send_video(
        self, session: VideoSession, video: bytes | AsyncIterator[VideoChunk]
    ) -> None:
        """Send one picture or a live, caller-paced stream of encoded pictures."""
        if session is not self._session:
            return
        if isinstance(video, bytes):
            self._send(session, video, "h264", None)
            return
        async for chunk in video:
            if session is not self._session:
                return
            if chunk.data:
                self._send(session, chunk.data, chunk.codec, chunk.timestamp_ms)
            if chunk.is_final:
                break
