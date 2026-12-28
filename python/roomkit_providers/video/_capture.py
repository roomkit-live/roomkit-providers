"""Lifecycle shared by continuous video sources with a blocking device reader."""

from __future__ import annotations

import asyncio
import logging
import threading
import time
from abc import abstractmethod
from collections.abc import AsyncIterator, Callable
from dataclasses import dataclass, field
from typing import Any
from uuid import uuid4

from roomkit.video import (
    VideoBackend,
    VideoChunk,
    VideoDisconnectCallback,
    VideoFrame,
    VideoReceivedCallback,
    VideoSession,
    VideoSessionReadyCallback,
    VideoSessionState,
)

from ._notifications import Notifications

logger = logging.getLogger(__name__)


@dataclass
class _Capture:
    """One clock per session, with at most one reader at a time."""

    started: float = field(default_factory=time.monotonic)
    sequence: int = 0
    first: bool = True
    thread: threading.Thread | None = None
    stop: threading.Event = field(default_factory=threading.Event)
    release_error: Exception | None = None


class CaptureBackend(VideoBackend):
    """Keep a single reader per session. A pause only stops its current reader."""

    def __init__(self, fps: int, metadata: dict[str, Any]) -> None:
        self._fps = fps
        self._metadata = metadata
        self._notifications = Notifications()
        self._closing = 0
        self._drain = asyncio.Lock()
        self._sessions: dict[str, VideoSession] = {}
        self._captures: dict[str, _Capture] = {}

        self._video_received_callbacks: list[VideoReceivedCallback] = []
        self._session_ready_callbacks: list[VideoSessionReadyCallback] = []
        self._disconnect_callbacks: list[VideoDisconnectCallback] = []

    async def connect(
        self,
        room_id: str,
        participant_id: str,
        channel_id: str,
        *,
        metadata: dict[str, Any] | None = None,
    ) -> VideoSession:
        if self._closing:
            raise RuntimeError("Capture backend is closing")
        session_id = uuid4().hex
        session_meta = {
            **self._metadata,
            "fps": self._fps,
            "backend": self.name,
            **(metadata or {}),
        }
        session = VideoSession(
            id=session_id,
            room_id=room_id,
            participant_id=participant_id,
            channel_id=channel_id,
            state=VideoSessionState.ACTIVE,
            metadata=session_meta,
        )
        self._sessions[session_id] = session
        self._captures[session_id] = _Capture()
        return session

    async def disconnect(self, session: VideoSession) -> None:
        await self._end(session)

    async def _end(self, session: VideoSession) -> bool:
        if self._sessions.get(session.id) is not session:
            return False
        active = session.state != VideoSessionState.ENDED
        session.state = VideoSessionState.ENDED
        await self.stop_capture(session)
        self._captures.pop(session.id, None)
        return active

    async def send_video(
        self,
        session: VideoSession,
        video: bytes | AsyncIterator[VideoChunk],
    ) -> None:
        """Capture devices only produce inbound video."""

    def get_session(self, session_id: str) -> VideoSession | None:
        return self._sessions.get(session_id)

    def list_sessions(self, room_id: str) -> list[VideoSession]:
        return [
            s
            for s in self._sessions.values()
            if s.room_id == room_id and s.state != VideoSessionState.ENDED
        ]

    async def close(self) -> None:
        # A disconnect listener may itself call close. Keep admission closed
        # until all callers finish, without holding the drain lock over callbacks.
        self._closing += 1
        try:
            failure = await self._stop_readers()
            await self._notifications.drain()
            if failure is not None:
                raise failure
        finally:
            self._closing -= 1

    async def _stop_readers(self) -> BaseException | None:
        async with self._drain:
            for capture in self._captures.values():
                capture.stop.set()
            sessions = list(self._sessions.values())
            results = await asyncio.gather(
                *(self._end(session) for session in sessions), return_exceptions=True
            )
            for result in results:
                if isinstance(result, BaseException):
                    return result
            self._sessions.clear()
            return None

    # -------------------------------------------------------------------------
    # Capture control
    # -------------------------------------------------------------------------

    def _active_capture(self, session: VideoSession) -> _Capture:
        capture = self._captures.get(session.id)
        if (
            self._closing
            or self._sessions.get(session.id) is not session
            or session.state == VideoSessionState.ENDED
            or capture is None
        ):
            raise RuntimeError("Capture session is unavailable")
        return capture

    async def start_capture(self, session: VideoSession) -> None:
        """Start or resume capture on this session's original frame timeline."""
        capture = self._active_capture(session)
        if capture.thread is not None and capture.stop.is_set():
            # A previous stop may have been cancelled while waiting for a read.
            await self.stop_capture(session)
            capture = self._active_capture(session)
        if capture.thread is not None:
            logger.warning("Capture already active for session %s", session.id[:8])
            return

        # A stopped reader may still have several joiners. Give the next one
        # its own release result while keeping the same frame timeline.
        capture = _Capture(started=capture.started, sequence=capture.sequence)
        self._captures[session.id] = capture
        self._start_reader(session, capture)
        for callback in tuple(self._session_ready_callbacks):
            if (
                self._captures.get(session.id) is not capture
                or capture.stop.is_set()
                or session.state == VideoSessionState.ENDED
            ):
                return
            result = callback(session)
            if hasattr(result, "__await__"):
                await result

    @abstractmethod
    def _start_reader(self, session: VideoSession, capture: _Capture) -> None:
        """Acquire the device or start a worker that owns the device."""

    def _start_worker(
        self,
        session: VideoSession,
        capture: _Capture,
        read: Callable[[asyncio.AbstractEventLoop], None],
    ) -> None:
        thread = threading.Thread(
            target=self._run_reader,
            args=(session, capture, asyncio.get_running_loop(), read),
            name=f"{self.name}-{session.id[:8]}",
            daemon=True,
        )
        capture.thread = thread
        try:
            thread.start()
        except Exception:
            capture.thread = None
            raise

    def _run_reader(
        self,
        session: VideoSession,
        capture: _Capture,
        loop: asyncio.AbstractEventLoop,
        read: Callable[[asyncio.AbstractEventLoop], None],
    ) -> None:
        try:
            read(loop)
        except Exception:
            logger.exception("%s failed for session %s", self.name, session.id[:8])
        finally:
            if not capture.stop.is_set() and not loop.is_closed():
                loop.call_soon_threadsafe(self._lost, session, capture)

    def _publish(
        self,
        session: VideoSession,
        capture: _Capture,
        loop: asyncio.AbstractEventLoop,
        data: bytes,
        width: int,
        height: int,
    ) -> None:
        """Timestamp each delivered frame on the session clock, including after a pause."""
        if capture.stop.is_set():
            return
        frame = VideoFrame(
            data=data,
            codec="raw_rgb24",
            width=width,
            height=height,
            timestamp_ms=(time.monotonic() - capture.started) * 1000.0,
            keyframe=capture.first,
            sequence=capture.sequence,
        )
        capture.first = False
        capture.sequence += 1
        loop.call_soon_threadsafe(self._deliver, session, capture, frame)

    def _deliver(self, session: VideoSession, capture: _Capture, frame: VideoFrame) -> None:
        # A queued frame cannot outlive a pause, a restart or a disconnect.
        if self._captures.get(session.id) is not capture or capture.stop.is_set():
            return
        for callback in tuple(self._video_received_callbacks):
            try:
                callback(session, frame)
            except Exception:
                logger.exception("Video callback failed for session %s", session.id[:8])

    async def stop_capture(self, session: VideoSession) -> None:
        """Stop capturing and release the device for a session."""
        capture = self._captures.get(session.id)
        if self._sessions.get(session.id) is not session or not capture or not capture.thread:
            return
        thread = capture.thread
        capture.stop.set()
        await asyncio.to_thread(thread.join, 3.0)
        if thread.is_alive():
            raise RuntimeError("Capture worker did not stop within three seconds")
        if capture.thread is thread:
            capture.thread = None
        if capture.release_error is not None:
            raise RuntimeError("Device release failed") from capture.release_error
        logger.info("Capture stopped for session %s", session.id[:8])

    def _lost(self, session: VideoSession, capture: _Capture) -> None:
        """An explicit stop or a later reader wins over queued failures."""
        if self._captures.get(session.id) is not capture or capture.stop.is_set():
            return
        self._captures.pop(session.id)
        session.state = VideoSessionState.ENDED
        self._notifications.start(lambda: self._notify_disconnect(session))

    async def _notify_disconnect(self, session: VideoSession) -> None:
        for callback in tuple(self._disconnect_callbacks):
            try:
                result = callback(session)
                if hasattr(result, "__await__"):
                    await result
            except Exception:
                logger.exception("Disconnect callback failed for session %s", session.id[:8])

    def on_video_received(self, callback: VideoReceivedCallback) -> None:
        self._video_received_callbacks.append(callback)

    def on_session_ready(self, callback: VideoSessionReadyCallback) -> None:
        self._session_ready_callbacks.append(callback)

    def on_client_disconnected(self, callback: VideoDisconnectCallback) -> None:
        self._disconnect_callbacks.append(callback)
