"""SIP calls with optional video, negotiated by the native UDP listener."""

from __future__ import annotations

import logging
from typing import Any

from roomkit.video import AudioVideoBackend
from roomkit.voice import VoiceSession

from ._call_media import Video
from ._sip import SIPVoiceBackend

logger = logging.getLogger(__name__)


class SIPVideoBackend(SIPVoiceBackend, AudioVideoBackend):
    """Answer audio and video calls on a shared SIP listener.

    H.264 is the default video codec. VP8 and VP9 can be selected with
    supported_video_codecs. Outbound calls use audio only.
    """

    def __init__(self, *, supported_video_codecs: list[str] | None = None, **kwargs: Any) -> None:
        self._supported_video_codecs = supported_video_codecs or ["H264"]
        super().__init__(**kwargs)

    @property
    def name(self) -> str:
        return "SIP-AV"

    @property
    def video(self) -> Video:
        return self._calls.video

    async def connect(
        self,
        room_id: str,
        participant_id: str,
        channel_id: str,
        *,
        metadata: dict[str, Any] | None = None,
    ) -> VoiceSession:
        session = await super().connect(room_id, participant_id, channel_id, metadata=metadata)
        if track := self.video.get_session(session.id):
            track.room_id, track.channel_id = room_id, channel_id
        return session
