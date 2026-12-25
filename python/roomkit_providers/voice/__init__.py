"""Audio transports, including video on the same SIP or RTP connection."""

from __future__ import annotations

from importlib import import_module
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from ._buzz_huddle import (
        KIND_HUDDLE_STARTED,
        BuzzHuddleBackend,
        BuzzHuddleWatcher,
        huddle_announcement_parser,
    )
    from ._pacer import OutboundAudioPacer
    from ._rtp import RTPVoiceBackend
    from ._rtp_video import RTPVideoBackend
    from ._sip import SIPVoiceBackend
    from ._sip_audio import SIPAudioMixin
    from ._sip_auth import AuthResolver, InviteFilter, InviteFilterDecision, SIPAuthMixin
    from ._sip_calling import SIPCallingMixin
    from ._sip_transport import SIPRealtimeTransport
    from ._sip_types import PT_G722, PT_PCMA, PT_PCMU
    from ._sip_video import SIPVideoBackend
    from ._twilio_ws import TWILIO_SAMPLE_RATE, TwilioWebSocketBackend
    from ._webtransport import WebTransportBackend, WebTransportConnectRequest

_MODULES = {
    "AuthResolver": "_sip_auth",
    "BuzzHuddleBackend": "_buzz_huddle",
    "BuzzHuddleWatcher": "_buzz_huddle",
    "InviteFilter": "_sip_auth",
    "InviteFilterDecision": "_sip_auth",
    "KIND_HUDDLE_STARTED": "_buzz_huddle",
    "OutboundAudioPacer": "_pacer",
    "PT_G722": "_sip_types",
    "PT_PCMA": "_sip_types",
    "PT_PCMU": "_sip_types",
    "RTPVideoBackend": "_rtp_video",
    "RTPVoiceBackend": "_rtp",
    "SIPAudioMixin": "_sip_audio",
    "SIPAuthMixin": "_sip_auth",
    "SIPCallingMixin": "_sip_calling",
    "SIPRealtimeTransport": "_sip_transport",
    "SIPVideoBackend": "_sip_video",
    "SIPVoiceBackend": "_sip",
    "TWILIO_SAMPLE_RATE": "_twilio_ws",
    "TwilioWebSocketBackend": "_twilio_ws",
    "WebTransportBackend": "_webtransport",
    "WebTransportConnectRequest": "_webtransport",
    "huddle_announcement_parser": "_buzz_huddle",
}

__all__ = [
    "AuthResolver",
    "BuzzHuddleBackend",
    "BuzzHuddleWatcher",
    "InviteFilter",
    "InviteFilterDecision",
    "KIND_HUDDLE_STARTED",
    "OutboundAudioPacer",
    "PT_G722",
    "PT_PCMA",
    "PT_PCMU",
    "RTPVideoBackend",
    "RTPVoiceBackend",
    "SIPAudioMixin",
    "SIPAuthMixin",
    "SIPCallingMixin",
    "SIPRealtimeTransport",
    "SIPVideoBackend",
    "SIPVoiceBackend",
    "TWILIO_SAMPLE_RATE",
    "TwilioWebSocketBackend",
    "WebTransportBackend",
    "WebTransportConnectRequest",
    "huddle_announcement_parser",
]


def __getattr__(name: str) -> Any:
    if name not in _MODULES:
        raise AttributeError(name)
    value = getattr(import_module(f".{_MODULES[name]}", __name__), name)
    globals()[name] = value
    return value
