"""SIP voice calls on the native UDP listener."""

from __future__ import annotations

import asyncio
from collections.abc import Callable
from typing import Any

from roomkit.models import ProtocolTrace
from roomkit.voice import (
    AudioReceivedCallback,
    BargeInCallback,
    SessionReadyCallback,
    VoiceBackend,
    VoiceCapability,
    VoiceSession,
)

from roomkit_providers.voice._sip_audio import SIPAudioMixin
from roomkit_providers.voice._sip_auth import SIPAuthMixin
from roomkit_providers.voice._sip_calling import SIPCallingMixin
from roomkit_providers.voice._sip_policy import SipPolicy
from roomkit_providers.voice._sip_types import (
    PT_G722,
    PT_PCMA,
    PT_PCMU,
    CallCallback,
    DTMFReceivedCallback,
    SIPSessionState,
    logger,
    wrap_async,
)

from ._call_media import Calls, Media
from ._sip_types import parse_bye_reason
from ._support import (
    AudioPlayedCallback,
    TransportDisconnectCallback,
    subscribe_callback,
)

__all__ = [
    "PT_G722",
    "PT_PCMA",
    "PT_PCMU",
    "SIPVoiceBackend",
]


class SIPVoiceBackend(SIPAuthMixin, SIPCallingMixin, SIPAudioMixin, VoiceBackend):
    """SIP listener for incoming and outgoing audio calls.
    Args:
        local_sip_addr: ``(host, port)`` to bind the SIP listener.
        local_rtp_ip: IP address for RTP media binding.
        advertised_ip: Public IP to advertise in SDP ``c=``/``o=`` lines
            and SIP Contact/Via headers when behind NAT.  RTP sockets
            still bind to *local_rtp_ip*.  Default ``None`` (use the
            resolved local IP for everything).
        trusted_peers: Optional list of allowed SIP (IP, UDP port) pairs.
            An empty list blocks every peer. Digest checks still apply.
        trusted_media_ips: Extra IPs allowed in SDP besides the signaling peer.
            Both SIP backends check media destinations even when the lists
            are omitted. Use IP literals.
        rtp_port_start: First RTP port to allocate.
        rtp_port_end: Last RTP port in the allocation range.
        supported_codecs: List of payload type numbers to accept
            (default ``[PT_G722, PT_PCMU, PT_PCMA]``).
        dtmf_payload_type: RTP payload type for RFC 4733 DTMF events.
        user_agent: Value for the SIP ``User-Agent`` header in responses.
        server_name: SDP session name (``s=`` line) in answers.
        jitter_capacity: Maximum number of packets the RTP jitter buffer
            can hold.  Default 32 (~640 ms at 20 ms/packet).
        jitter_prefetch: Number of packets to accumulate before starting
            playout.  Default 0 (start immediately, optimised for low
            latency).
        skip_audio_gaps: When ``True`` (default), gaps in the RTP stream
            are skipped rather than stalling the jitter buffer.
        plc: When ``True`` (default), packets confirmed lost are replaced
            with concealment PCM (last-frame repetition
            fading to silence), keeping the inbound stream temporally
            continuous for the pipeline (recorder duration, AEC alignment).
            Effective only with ``skip_audio_gaps``.  The per-session
            ``concealed_frames`` counter is exposed in session metadata.
        cn: When ``True``, outbound silence carries RFC 3389 comfort noise
            instead of dead air.  Default ``False``.
        cn_payload_type: RTP payload type for comfort noise (default 13,
            the static CN assignment).
        playout: When ``True``, inbound audio is delivered on a steady
            clock through the adaptive playout buffer — depth tracks
            the measured network jitter (EWMA), with deadline-based
            concealment.  The inbound defense for jittery links (WiFi
            callers, congested paths).  ``jitter_prefetch`` only applies
            when this is off.  Default ``False``.
        playout_max_delay_ms: Upper bound on the adaptive buffer depth —
            the most latency playout may add to absorb jitter (default 200).
        duplicate_tx: When ``True``, every outbound RTP datagram is sent
            twice — the duplicate rides the next frame's send, ~20 ms
            later.  Receivers dedupe by sequence number, so
            no negotiation is needed; bandwidth doubles.  The outbound
            defense for lossy links.  Default ``False``.
        symmetric_rtp: Must be false. Use trusted_media_ips for known relays.
        rtp_inactivity_timeout: Seconds of RTP silence before forcing
            session disconnect (safety net for missed BYE).  Set to 0
            to disable.  Default 30.
        rtp_establishment_timeout: Seconds an answered session may hold its
            RTP port without ever receiving a packet.  ``rtp_inactivity_timeout``
            cannot cover this — it measures time since the last packet, and
            there has been none — so a caller that takes the 200 OK and then
            stays silent would hold a port, a socket and an RTCP task for the
            life of the process.  Set to 0 to disable.  Default 60.
        max_sessions: Maximum concurrent sessions.  Further INVITEs are
            answered ``503 Service Unavailable`` with a ``Retry-After``
            rather than allowed to drain the RTP port pool.  Set to 0 for
            no limit.  Default 0 — deployments behind a trusted PBX are
            already bounded by it; set this whenever the port is reachable
            more widely.
        auth_users: Optional snapshot of ``username → password`` for
            inbound digest authentication.  When set, incoming INVITEs
            without valid credentials are challenged with 401.  For
            multi-tenant or large credential stores prefer
            :meth:`set_auth_resolver` instead — the resolver is consulted
            on every authentication attempt, so the application owns
            credential storage.

            **Authentication is off unless one of the two is configured.**
            With neither, every INVITE that reaches the port is accepted,
            and the caller also chooses its own room and session via
            ``X-Room-ID`` / ``X-Session-ID``.  That is the intended shape
            behind a trusted PBX, which sets those headers itself; it is a
            hole anywhere else.  See the Security Hardening guide.
        auth_realm: Realm string used in the ``WWW-Authenticate``
            challenge header (default ``"roomkit"``).
        send_silence_on_answer: Seconds of PCM silence to push through
            the outbound RTP pacer immediately after an outbound call is
            answered.  Used to unblock PSTN trunks whose RTP receivers
            wait for a packet from the caller before forwarding carrier
            audio ("symmetric RTP learning" / NAT latching).  Default
            ``0.0`` (disabled).  Typical value when needed: ``0.5``.
        outbound_silence_fill: When ``True``, the outbound audio pacer
            emits a 20 ms PCM silence frame whenever its queue runs dry,
            instead of stalling the RTP stream.  Keeps RTP flowing at a
            steady 50 pps so PSTN endpoints (which lack packet loss
            concealment) don't perceive glitches at sentence boundaries.
            Default ``False`` (pacer pauses during idle gaps).
        pacer_prebuffer_ms: Milliseconds of audio the outbound pacer
            accumulates before its first send.  Default ``80``.
        pacer_jitter_headroom_ms: Milliseconds of lead the outbound pacer
            keeps over wall-clock so the remote jitter buffer always has a
            safety margin.  Larger values absorb longer host-side stalls at
            the cost of barge-in latency.  Default ``60``.
    """

    _sip_policy: SipPolicy | None = None
    _supported_video_codecs: list[str] = []

    def __init__(
        self,
        *,
        local_sip_addr: tuple[str, int] = ("0.0.0.0", 5060),  # nosec B104
        local_rtp_ip: str = "0.0.0.0",  # nosec B104
        advertised_ip: str | None = None,
        trusted_peers: list[tuple[str, int]] | None = None,
        trusted_media_ips: list[str] | None = None,
        rtp_port_start: int = 10000,
        rtp_port_end: int = 20000,
        supported_codecs: list[int] | None = None,
        dtmf_payload_type: int = 101,
        user_agent: str | None = None,
        server_name: str = "-",
        jitter_capacity: int = 32,
        jitter_prefetch: int = 0,
        skip_audio_gaps: bool = True,
        plc: bool = True,
        cn: bool = False,
        cn_payload_type: int = 13,
        playout: bool = False,
        playout_max_delay_ms: int = 200,
        duplicate_tx: bool = False,
        symmetric_rtp: bool = False,
        rtp_inactivity_timeout: float = 30.0,
        rtp_establishment_timeout: float = 60.0,
        max_sessions: int = 0,
        auth_users: dict[str, str] | None = None,
        auth_realm: str = "roomkit",
        send_silence_on_answer: float = 0.0,
        outbound_silence_fill: bool = False,
        pacer_prebuffer_ms: float = 80,
        pacer_jitter_headroom_ms: float = 60,
    ) -> None:
        if symmetric_rtp:
            raise ValueError(
                "symmetric_rtp is unsupported. Set trusted_media_ips for known relays."
            )
        if trusted_peers is not None or trusted_media_ips is not None:
            self._sip_policy = SipPolicy(
                local_sip_addr, trusted_peers, trusted_media_ips, symmetric_rtp
            )
        self._local_sip_addr = local_sip_addr
        self._local_rtp_ip = local_rtp_ip
        self._advertised_ip = advertised_ip
        self._rtp_port_start = rtp_port_start
        self._rtp_port_end = rtp_port_end
        self._supported_codecs = supported_codecs or [PT_G722, PT_PCMU, PT_PCMA]
        self._dtmf_payload_type = dtmf_payload_type
        self._user_agent = user_agent
        self._server_name = server_name
        self._jitter_capacity = jitter_capacity
        self._jitter_prefetch = jitter_prefetch
        self._skip_audio_gaps = skip_audio_gaps
        self._plc = plc
        self._cn = cn
        self._cn_payload_type = cn_payload_type
        self._playout = playout
        self._playout_max_delay_ms = playout_max_delay_ms
        self._duplicate_tx = duplicate_tx
        self._rtp_inactivity_timeout = rtp_inactivity_timeout
        self._rtp_establishment_timeout = rtp_establishment_timeout
        self._max_sessions = max_sessions
        self._send_silence_on_answer = send_silence_on_answer
        self._outbound_silence_fill = outbound_silence_fill
        self._pacer_prebuffer_ms = pacer_prebuffer_ms
        self._pacer_jitter_headroom_ms = pacer_jitter_headroom_ms

        # Inbound authentication
        self._auth_users = dict(auth_users) if auth_users is not None else None
        self._auth_realm = auth_realm
        self._auth_resolver = None
        self._invite_filter = None
        self._session_states: dict[str, SIPSessionState] = {}
        self._invite_tasks: set[asyncio.Task[None]] = set()
        self._closing = False
        self._close_task: asyncio.Task[None] | None = None

        # Callback registrations
        self._audio_played_callbacks: list[AudioPlayedCallback] = []
        self._audio_received_callback: AudioReceivedCallback | None = None
        self._audio_subscribers: list[AudioReceivedCallback] = []
        self._barge_in_callbacks: list[BargeInCallback] = []
        self._dtmf_callbacks: list[DTMFReceivedCallback] = []
        self._session_ready_callbacks: list[SessionReadyCallback] = []
        self._on_call_callback: CallCallback | None = None
        self._disconnect_callbacks: list[CallCallback] = []

        self._trace_emitter: Callable[..., Any] | None = None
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
            trusted_peers=trusted_peers,
            trusted_media_ips=trusted_media_ips,
        )
        self._calls = Calls(self, "sip" if self._supported_video_codecs else "sip_voice", options)
        self._stopping: set[asyncio.Task[None]] = set()

    @property
    def name(self) -> str:
        return "SIP"

    @property
    def capabilities(self) -> VoiceCapability:
        return VoiceCapability.DTMF_SIGNALING | VoiceCapability.INTERRUPTION

    async def start(self) -> None:
        if self._closing:
            raise RuntimeError("SIP backend closed")
        self._local_sip_addr = await self._calls.transport.start()
        self._calls.start()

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
        outgoing = session.metadata.get("direction") == "outbound"
        self._trace_call(session, "outbound" if outgoing else "inbound", "INVITE")
        self._trace_call(session, "inbound" if outgoing else "outbound", "200 OK")

    def _detach_media(self, session: VoiceSession) -> None:
        header = session.metadata.pop("sip_bye_reason", None)
        if header is not None:
            if reason := parse_bye_reason(f"Reason: {header}"):
                session.metadata["bye_reason"] = reason
        self._trace_call(session, "inbound" if header is not None else "outbound", "BYE")
        state = self._session_states.pop(session.id)
        if state.playback_task is not None:
            state.playback_task.cancel()
        if state.pacer is not None:
            state.pacer.interrupt()
            task = asyncio.create_task(state.pacer.stop())
            self._stopping.add(task)
            task.add_done_callback(self._stopping.discard)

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

    # -------------------------------------------------------------------------
    # Callbacks
    # -------------------------------------------------------------------------

    def set_trace_emitter(self, emitter: Callable[..., Any] | None) -> None:
        self._trace_emitter = emitter

    @property
    def supports_playback_callback(self) -> bool:
        """Report RTP emission and the estimated remote playback boundary."""
        return True

    def on_audio_played(self, callback: AudioPlayedCallback) -> Callable[[], None]:
        return subscribe_callback(self._audio_played_callbacks, wrap_async(callback))

    def on_audio_received(self, callback: AudioReceivedCallback) -> None:
        self._audio_received_callback = callback

    def subscribe_audio_received(self, callback: AudioReceivedCallback) -> Callable[[], None]:
        """Subscribe alongside the primary audio handler without replacing it.

        Returns an idempotent unsubscribe function. SIP realtime adapters use
        this to share a listener without retaining chains of ended calls.
        """
        return subscribe_callback(self._audio_subscribers, wrap_async(callback))

    def on_session_ready(self, callback: SessionReadyCallback) -> None:
        self._session_ready_callbacks.append(callback)

    def on_barge_in(self, callback: BargeInCallback) -> None:
        self._barge_in_callbacks.append(callback)

    def on_dtmf_received(self, callback: DTMFReceivedCallback) -> DTMFReceivedCallback:
        """Register a callback for inbound DTMF digits (RFC 4733)."""
        self._dtmf_callbacks.append(wrap_async(callback))
        return callback

    def on_call(self, callback: CallCallback) -> CallCallback:
        """Register a callback for incoming SIP calls.

        Fired after the INVITE has been accepted and the RTP session is
        active.  Accepts both sync and async callbacks.  Can be used as
        a decorator::

            @backend.on_call
            async def handle_call(session):
                await kit.process_inbound(
                    parse_voice_session(session, channel_id="voice")
                )
        """
        self._on_call_callback = wrap_async(callback)
        return callback

    def on_call_disconnected(self, callback: CallCallback) -> CallCallback:
        """Register a callback for remote BYE (call hangup).

        In SIP, call disconnect and client disconnect are the same event
        (a BYE terminates the dialog).  Callbacks registered here and via
        :meth:`on_client_disconnected` share the same list and are all
        fired on any disconnect.  Do not register the same function via
        both methods.
        """
        self._disconnect_callbacks.append(wrap_async(callback))
        return callback

    def on_client_disconnected(self, callback: TransportDisconnectCallback) -> Callable[[], None]:
        """Register callback for client disconnection (base-class API).

        In SIP, this is equivalent to :meth:`on_call_disconnected` — both
        register into the same callback list.  Fired on remote BYE or
        RTP inactivity timeout.
        """
        return subscribe_callback(self._disconnect_callbacks, wrap_async(callback))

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
