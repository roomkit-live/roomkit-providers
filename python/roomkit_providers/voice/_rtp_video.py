"""Audio and H.264 on two native RTP/RTCP pairs per call."""

from __future__ import annotations

import asyncio
import json
from collections.abc import Callable
from contextlib import AsyncExitStack
from typing import Any

from roomkit.video import AudioVideoBackend
from roomkit.voice import VoiceSession

from ._call_media import Calls, Media, Video
from ._rtp import RTPVoiceBackend
from ._support import subscribe_callback


async def _lease(stack: AsyncExitStack, allocator: Any) -> int | None:
    if allocator is None or isinstance(allocator, tuple):
        return None
    port, control = await allocator.allocate()
    stack.push_async_callback(allocator.release, port)
    if not 0 < port < 65535 or port % 2 or control != port + 1:
        raise ValueError("expected an even RTP port and adjacent RTCP port")
    return port


class RTPVideoBackend(RTPVoiceBackend, AudioVideoBackend):
    """One voice call and a parallel H.264 track, both handled in Rust."""

    def _load_transport(self) -> None:
        # The shared voice constructor configures playback and callbacks.
        # Construct the combined transport after reading both sets of options.
        pass

    def __init__(
        self,
        *,
        video_local_addr: tuple[str, int] = ("0.0.0.0", 0),  # nosec B104
        video_remote_addr: tuple[str, int] | None = None,
        video_payload_type: int = 96,
        video_clock_rate: int = 90000,
        video_port_allocator: Any | None = None,
        **kwargs: Any,
    ) -> None:
        super().__init__(**kwargs)
        self._video_remote_addr = video_remote_addr
        self._video_port_allocator = video_port_allocator
        self._leases: dict[str, AsyncExitStack] = {}
        self._disconnect_callbacks: list[Callable[..., Any]] = []
        self._calls = Calls(
            self,
            "rtp",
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
                video_local_addr=video_local_addr,
                video_remote_addr=video_remote_addr,
                video_payload_type=video_payload_type,
                video_clock_rate=video_clock_rate,
                video_port_allocator=video_port_allocator
                if isinstance(video_port_allocator, tuple)
                else None,
            ),
        )
        self._lifecycle = asyncio.Lock()

    @property
    def name(self) -> str:
        return "RTP-AV"

    @property
    def video(self) -> Video:
        return self._calls.video

    def on_client_disconnected(self, callback: Callable[..., Any]) -> Callable[[], None]:
        return subscribe_callback(self._disconnect_callbacks, callback)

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
            "video_remote_addr": data.pop("video_remote_addr", None) or self._video_remote_addr,
        }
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
        self._rtp_sessions[media.session.id] = media

    def _detach_media(self, session: VoiceSession) -> None:
        self._rtp_sessions.pop(session.id, None)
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
