"""SIP calls with optional video, negotiated by the native UDP listener."""

from __future__ import annotations

import asyncio
import inspect
import json
import logging
import socket
from typing import Any

from roomkit.models import ProtocolTrace
from roomkit.video import AudioVideoBackend
from roomkit.voice import VoiceSession

from ._call_media import Calls, Media, Video
from ._sip import SIPVoiceBackend
from ._sip_audio import _format_q850_reason
from ._sip_auth import AuthResolver, InviteFilter
from ._sip_types import PT_PCMU, SIPSessionState, parse_bye_reason

logger = logging.getLogger(__name__)


class SIPVideoBackend(SIPVoiceBackend, AudioVideoBackend):
    """Answer audio and video calls on a shared SIP listener.

    H.264 is the default video codec. VP8 and VP9 can be selected with
    supported_video_codecs. Outbound calls use audio only.
    """

    def _load_transport(self) -> None:
        # Both media paths use the native listener initialized below.
        pass

    def __init__(self, *, supported_video_codecs: list[str] | None = None, **kwargs: Any) -> None:
        if kwargs.get("symmetric_rtp"):
            raise ValueError(
                "symmetric_rtp is unsupported. Set trusted_media_ips for known relays."
            )
        super().__init__(**kwargs)
        self._supported_video_codecs = supported_video_codecs or ["H264"]
        options = {
            key: getattr(self, "_" + key)
            for key in (
                "local_sip_addr",
                "local_rtp_ip",
                "advertised_ip",
                "rtp_port_start",
                "rtp_port_end",
                "supported_codecs",
                "dtmf_payload_type",
                "max_sessions",
                "rtp_establishment_timeout",
                "rtp_inactivity_timeout",
                "auth_realm",
                "supported_video_codecs",
                "user_agent",
                "server_name",
                "jitter_capacity",
                "jitter_prefetch",
                "skip_audio_gaps",
                "plc",
                "cn",
                "cn_payload_type",
                "playout",
                "playout_max_delay_ms",
                "duplicate_tx",
            )
        }
        options.update(
            auth_users=self._auth_users or {},
            trusted_peers=kwargs.get("trusted_peers"),
            trusted_media_ips=kwargs.get("trusted_media_ips"),
        )
        self._calls = Calls(self, "sip", options)
        self._stopping: set[asyncio.Task[None]] = set()

    @property
    def name(self) -> str:
        return "SIP-AV"

    @property
    def video(self) -> Video:
        return self._calls.video

    async def start(self) -> None:
        if self._closing:
            raise RuntimeError("SIP backend closed")
        self._local_sip_addr = await self._calls.transport.start()
        self._calls.start()

    def set_auth_resolver(self, resolver: AuthResolver | None) -> None:
        super().set_auth_resolver(resolver)
        self._configure()

    def set_invite_filter(self, invite_filter: InviteFilter | None) -> None:
        if invite_filter is not None:
            try:
                import aiosipua
            except ImportError as exc:
                raise ImportError("SIP invite filters require roomkit-providers[sip]") from exc
            self._incoming_api = aiosipua
        super().set_invite_filter(invite_filter)
        self._configure()

    def _configure(self) -> None:
        self._calls.transport.configure(
            self._auth_resolver is not None, self._invite_filter is not None
        )

    def _admit(self, event: Any) -> None:
        if event.kind() == "resolve":
            if self._auth_resolver is not None:
                try:
                    event.resolve(self._auth_resolver(event.id()))
                except Exception:
                    # Dropping the unanswered request rejects the call. Resolver
                    # exceptions may contain private credentials.
                    logger.warning("SIP credential lookup failed")
            return
        if len(self._invite_tasks) >= 128 or self._invite_filter is None:
            event.decide((503, "Service Unavailable"))
            return
        task = asyncio.create_task(self._check_invite(event), name="roomkit-invite-filter")
        self._invite_tasks.add(task)
        task.add_done_callback(self._invite_tasks.discard)

    async def _check_invite(self, event: Any) -> None:
        # Keep the public IncomingCall input for application routing hooks.
        # The call has no transport. Only Rust may answer the transaction.
        try:
            sip = self._incoming_api

            request = sip.SipMessage.parse(event.data())
            call = sip.IncomingCall(
                dialog=sip.create_dialog_from_request(request),
                invite=request,
                sdp_offer=sip.parse_sdp(request.text) if request.body else None,
                source_addr=event.peer(),
                user_agent=self._user_agent,
            )
            if self._invite_filter is None or self._closing:
                event.decide((503, "Service Unavailable"))
                return
            async with asyncio.timeout(30):
                result = self._invite_filter(call)
                if inspect.isawaitable(result):
                    result = await result
            event.decide(result)
        except Exception:
            logger.warning("SIP invite filter failed")
            event.decide((500, "Server Internal Error"))

    def _trace_call(self, session: VoiceSession, direction: str, summary: str) -> None:
        if self._trace_emitter is None:
            return
        # Omit INVITE credentials and raw packets from protocol traces.
        keys = ("call_id", "codec_sample_rate", "has_video", "bye_reason")
        try:
            self._trace_emitter(
                ProtocolTrace(
                    channel_id=session.channel_id,
                    direction=direction,
                    protocol="sip",
                    summary=summary,
                    session_id=session.id,
                    room_id=session.room_id,
                    metadata={k: session.metadata[k] for k in keys if k in session.metadata},
                )
            )
        except Exception:
            logger.warning("SIP trace callback failed")

    def _attach_media(self, media: Media) -> None:
        session = media.session
        rate = session.metadata["codec_sample_rate"]
        self._session_states[session.id] = SIPSessionState(
            session=session, call_session=media, codec_rate=rate
        )
        self._call_to_session[session.metadata["call_id"]] = session.id
        outgoing = session.metadata.get("direction") == "outbound"
        self._trace_call(session, "outbound" if outgoing else "inbound", "INVITE")
        self._trace_call(session, "inbound" if outgoing else "outbound", "200 OK")

    def _detach_media(self, session: VoiceSession) -> None:
        header = session.metadata.pop("sip_bye_reason", None)
        if header is not None:
            if reason := parse_bye_reason(f"Reason: {header}"):
                session.metadata["bye_reason"] = reason
        self._trace_call(session, "inbound" if header is not None else "outbound", "BYE")
        self._call_to_session.pop(session.metadata["call_id"], None)
        state = self._session_states.pop(session.id)
        if state.playback_task is not None:
            state.playback_task.cancel()
        if state.pacer is not None:
            state.pacer.interrupt()
            task = asyncio.create_task(state.pacer.stop())
            self._stopping.add(task)
            task.add_done_callback(self._stopping.discard)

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

    async def _endpoint(self, endpoint: tuple[str, int]) -> tuple[str, int]:
        family = socket.AF_INET6 if ":" in self._local_sip_addr[0] else socket.AF_INET
        rows = await asyncio.get_running_loop().getaddrinfo(
            *endpoint, type=socket.SOCK_DGRAM, family=family
        )
        return rows[0][4][:2]

    async def register(
        self,
        registrar_addr: tuple[str, int],
        *,
        username: str,
        password: str,
        domain: str | None = None,
        expires: int = 300,
    ) -> None:
        await self._calls.transport.register(
            await self._endpoint(registrar_addr), username, password, domain, expires
        )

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

    async def blind_transfer(
        self,
        session: VoiceSession,
        target: str,
        *,
        timeout: float = 30.0,  # noqa: ASYNC109
    ) -> int | None:
        if media := self._calls.find(session):
            return await self._calls.transport.transfer(media.handle, target, timeout)
        raise RuntimeError("Transfer requires an active outbound call")

    async def disconnect(
        self, session: VoiceSession, *, cause: int | None = None, text: str | None = None
    ) -> None:
        await self._calls.disconnect(session, _format_q850_reason(cause, text))

    async def close(self) -> None:
        if self._close_task is None:
            self._closing = True
            self._close_task = asyncio.create_task(self._stop_native())
        await asyncio.shield(self._close_task)

    async def _stop_native(self) -> None:
        try:
            await self._calls.close()
        finally:
            tasks = tuple(self._invite_tasks)
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, *self._stopping, return_exceptions=True)
