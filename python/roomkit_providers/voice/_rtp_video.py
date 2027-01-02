"""Audio and H.264 on two native RTP/RTCP pairs per call."""

from __future__ import annotations

from collections.abc import Callable
from typing import Any

from roomkit.video import AudioVideoBackend

from ._call_media import Video
from ._rtp import RTPVoiceBackend
from ._support import subscribe_callback


class RTPVideoBackend(RTPVoiceBackend, AudioVideoBackend):
    """One voice call and a parallel H.264 track, both handled in Rust."""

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
        self._video_options = dict(
            video_local_addr=video_local_addr,
            video_remote_addr=video_remote_addr,
            video_payload_type=video_payload_type,
            video_clock_rate=video_clock_rate,
            video_port_allocator=video_port_allocator
            if isinstance(video_port_allocator, tuple)
            else None,
        )
        self._video_port_allocator = video_port_allocator
        super().__init__(**kwargs)

    @property
    def name(self) -> str:
        return "RTP-AV"

    @property
    def video(self) -> Video:
        return self._calls.video

    def on_client_disconnected(self, callback: Callable[..., Any]) -> Callable[[], None]:
        return subscribe_callback(self._disconnect_callbacks, callback)
