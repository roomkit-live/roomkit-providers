"""Adapt the native call and its video facet to RoomKit's asyncio callbacks."""

from __future__ import annotations

import asyncio
import json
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
from roomkit.voice import DTMFEvent, VoiceSession, VoiceSessionState

from roomkit_providers import _native

logger = logging.getLogger(__name__)


class Media:
    """A call handle, retained even when an application moves the call to a room."""

    def __init__(self, transport: Any, handle: Any, session: VoiceSession) -> None:
        self.transport = transport
        self.handle = handle
        self.session = session
        self.receive: Callable[[bytes, int], None] | None = None

    def update_loss(self) -> None:
        counters = self.session.metadata
        counters["packets_lost"], counters["concealed_frames"] = self.handle.loss()

    def send_pcm(self, pcm: bytes) -> None:
        self.transport.audio(self.handle, pcm)

    def send_dtmf(self, digit: str, duration_ms: int) -> None:
        self.transport.digit(self.handle, digit, duration_ms)


class Video(CallVideoBackend):
    """Send encoded frames using the same native session as the voice path."""

    def __init__(self, owner: AudioVideoBackend, calls: Calls) -> None:
        super().__init__(owner)
        self._native_calls = calls

    def _media(self, session: VideoSession) -> Media | None:
        if self.get_session(session.id) is not session:
            return None
        return self._native_calls.active.get(session.id)

    async def send_video(
        self, session: VideoSession, video: bytes | AsyncIterator[VideoChunk]
    ) -> None:
        media = self._media(session)
        if media is None:
            return
        if isinstance(video, bytes):
            await media.transport.send(media.handle, video, False, None)
            return
        async for chunk in video:
            if self._media(session) is not media:
                return
            await media.transport.send(media.handle, chunk.data, chunk.keyframe, chunk.timestamp_ms)

    def send_video_sync(self, session: VideoSession, frame: VideoFrame) -> None:
        if media := self._media(session):
            media.transport.frame(media.handle, frame.data, frame.keyframe, frame.timestamp_ms)

    def request_keyframe(self, session: VideoSession) -> None:
        if media := self._media(session):
            media.transport.keyframe(media.handle)

    def set_video_passthrough(self, session_id: str, enabled: bool = True) -> None:
        if session_id in self._native_calls.active:
            self._native_calls.transport.passthrough(session_id, enabled)


def notify(callbacks: list[Callable[..., Any]], *args: Any) -> None:
    for callback in tuple(callbacks):
        try:
            callback(*args)
        except Exception:
            logger.exception("Call notification failed")


class Calls:
    """One asyncio reader per transport. SIP callbacks never run on Tokio workers."""

    def __init__(self, owner: Any, kind: str, options: dict[str, Any]) -> None:
        self.owner = owner
        self.transport = _native._CallTransport(kind, json.dumps(options, allow_nan=False))
        self.active: dict[str, Media] = {}
        self.video = Video(owner, self)
        self.reader: asyncio.Task[None] | None = None
        self.closing = False

    def start(self) -> None:
        if self.reader is None:
            self.reader = asyncio.create_task(self._read(), name="roomkit-call-media")

    def find(self, session: VoiceSession) -> Media | None:
        media = self.active.get(session.id)
        return media if media is not None and media.session is session else None

    def publish(self, handle: Any, extra: dict[str, Any] | None = None) -> VoiceSession:
        fields = json.loads(handle.describe())
        video = fields.pop("video")
        sid = fields["id"]
        if previous := self.active.get(sid):
            if previous.handle.same(handle):
                return previous.session
            self.end(previous)
        fields["metadata"] = {**(extra or {}), **fields["metadata"]}
        metadata = fields["metadata"]
        if isinstance(metadata.get("remote_addr"), list):
            metadata["remote_addr"] = tuple(metadata["remote_addr"])
        session = VoiceSession(**fields, state=VoiceSessionState.ACTIVE)
        media = Media(self.transport, handle, session)
        self.active[sid] = media
        # The video facet binds to the original voice session during _add.
        self.owner._attach_media(media)
        if video is not None:
            for key in ("video_local_addr", "video_remote_addr"):
                video[key] = tuple(video[key])
            self.video._add(
                VideoSession(
                    id=sid,
                    room_id=session.room_id,
                    participant_id=session.participant_id,
                    channel_id=session.channel_id,
                    state=VideoSessionState.ACTIVE,
                    metadata=video,
                )
            )
        media.receive = self.owner._make_audio_handler(session)
        if callback := getattr(self.owner, "_on_call_callback", None):
            notify([callback], session)
        notify(self.owner._session_ready_callbacks, session)
        if video is not None:
            self.video._ready(sid)
        return session

    def end(self, media: Media) -> None:
        session = media.session
        if self.find(session) is not media:
            return
        media.update_loss()
        self.active.pop(session.id)
        self.owner._detach_media(session)
        session.state = VoiceSessionState.ENDED
        self.video._ended(session.id)
        notify(self.owner._disconnect_callbacks, session)

    async def _read(self) -> None:
        while True:
            event = await self.transport.receive()
            if event is None:
                return
            try:
                self._dispatch(event)
            except Exception:
                logger.exception("Inbound call event failed")
            finally:
                del event

    def _dispatch(self, event: Any) -> None:
        kind = event.kind()
        if kind in ("invite", "resolve"):
            self.owner._admit(event)
            return
        if kind == "ready":
            handle = event.call()
            if not self.closing and not handle.ended():
                self.publish(handle)
            return
        sid = event.id()
        media = self.active.get(sid)
        if media is None or not event.belongs(media.handle):
            return
        if kind == "ended":
            details = json.loads(media.handle.describe())["metadata"]
            for key in ("disconnect_reason", "sip_bye_reason"):
                if key in details:
                    media.session.metadata[key] = details[key]
            self.end(media)
        elif kind == "audio" and media.receive is not None:
            media.update_loss()
            media.receive(event.data(), 0)
        elif kind == "digit":
            digit, duration = event.digit()
            notify(
                self.owner._dtmf_callbacks,
                media.session,
                DTMFEvent(digit=digit, duration_ms=duration),
            )
        elif kind == "video" and self.video._has_consumers():
            codec, ms, key, seq = event.frame()
            self.video._deliver(
                sid,
                VideoFrame(
                    data=event.data(), codec=codec, timestamp_ms=ms, keyframe=key, sequence=seq
                ),
            )

    async def disconnect(self, session: VoiceSession, reason: str | None = None) -> None:
        if media := self.find(session):
            try:
                await self.transport.disconnect(media.handle, reason)
            finally:
                self.end(media)

    async def close(self) -> None:
        self.closing = True
        try:
            await self.transport.close()
        finally:
            if self.reader is not None:
                self.reader.cancel()
                await asyncio.gather(self.reader, return_exceptions=True)
                self.reader = None
            for media in list(self.active.values()):
                self.end(media)
