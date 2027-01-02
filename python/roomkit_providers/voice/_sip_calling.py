"""Outgoing SIP operations on the native listener."""

from __future__ import annotations

import asyncio
import json
import socket
from typing import Any

from roomkit.voice import VoiceSession

from ._call_media import Calls
from ._sip_policy import SipPolicy
from ._sip_types import PT_G722, PT_PCMA, PT_PCMU


class SIPCallingMixin:
    """Register, dial, transfer and hang up active calls."""

    _sip_policy: SipPolicy | None
    _calls: Calls
    _local_sip_addr: tuple[str, int]
    _closing: bool
    _send_silence_on_answer: float

    async def _endpoint(self, endpoint: tuple[str, int]) -> tuple[str, int]:
        family = socket.AF_INET6 if ":" in self._local_sip_addr[0] else socket.AF_INET
        rows = await asyncio.get_running_loop().getaddrinfo(
            *endpoint, type=socket.SOCK_DGRAM, family=family
        )
        peer = rows[0][4][:2]
        if self._sip_policy is not None:
            self._sip_policy.require_peer(peer)
        return peer

    async def dial(
        self,
        to_uri: str,
        from_uri: str,
        proxy_addr: tuple[str, int],
        *,
        room_id: str | None = None,
        channel_id: str = "voice",
        codec: int = PT_PCMU,
        auth: Any | None = None,
        extra_headers: dict[str, str] | None = None,
        timeout: float = 30.0,  # noqa: ASYNC109
    ) -> VoiceSession:
        if codec not in (PT_PCMU, PT_PCMA, PT_G722):
            raise ValueError(f"Unsupported codec: {codec}")
        if self._calls.reader is None or self._closing:
            raise RuntimeError("start() must be called before dial()")
        options = dict(
            to_uri=to_uri,
            from_uri=from_uri,
            proxy_addr=await self._endpoint(proxy_addr),
            room_id=room_id,
            channel_id=channel_id,
            codec=codec,
            timeout=timeout,
            auth=(auth.username, auth.password) if auth is not None else None,
            extra_headers=list((extra_headers or {}).items()),
        )
        handle = await self._calls.transport.dial(json.dumps(options, allow_nan=False))
        # The independent SIP reader can already have delivered a remote BYE.
        if self._closing or handle.ended():
            raise RuntimeError("SIP call ended before dial returned")
        session = self._calls.publish(handle)
        if self._send_silence_on_answer > 0:
            samples = int(self._send_silence_on_answer * session.metadata["codec_sample_rate"])
            await self.send_audio(session, bytes(samples * 2))
        return session
