"""Shared types, constants, and helpers for the SIP voice backend."""

from __future__ import annotations

import asyncio
import inspect
import logging
import re
from collections.abc import Callable
from dataclasses import dataclass, field
from typing import Any

from roomkit.voice import DTMFEvent, VoiceSession

logger = logging.getLogger("roomkit.voice.sip")

# Well-known RTP payload types (RFC 3551)
PT_PCMU = 0  # G.711 µ-law, 8 kHz
PT_PCMA = 8  # G.711 A-law, 8 kHz
PT_G722 = 9  # G.722, 16 kHz audio (8 kHz RTP clock)
# Callback types
DTMFReceivedCallback = Callable[["VoiceSession", DTMFEvent], Any]
CallCallback = Callable[["VoiceSession"], Any]


@dataclass
class SIPSessionState:
    """Consolidated per-session state for SIP backend."""

    session: VoiceSession
    call_session: Any = None
    codec_rate: int = 8000
    send_buffer: bytearray = field(default_factory=bytearray)
    pacer: Any = None
    playback_task: asyncio.Task[None] | None = None
    is_playing: bool = False
    # Estimated remote playback deadline, based on actual PCM packets sent.
    playback_until: float = 0.0
    playback_generation: int = 0


def log_fire_and_forget_exception(task: asyncio.Task[Any]) -> None:
    """Done callback — log exceptions from fire-and-forget async wrappers."""
    if task.cancelled():
        return
    exc = task.exception()
    if exc is not None:
        logger.error("Fire-and-forget task %s failed: %s", task.get_name(), exc)


def wrap_async(callback: Callable[..., Any]) -> Callable[..., Any]:
    """Wrap an async callback so it can be fired from sync context.

    If *callback* is a coroutine function it is wrapped in
    ``asyncio.create_task``.  Sync callbacks are returned unchanged.
    """
    if inspect.iscoroutinefunction(callback):
        orig = callback

        def _wrapper(*args: Any, **kwargs: Any) -> None:
            task = asyncio.get_running_loop().create_task(orig(*args, **kwargs))
            task.add_done_callback(log_fire_and_forget_exception)

        return _wrapper
    return callback


# RFC 3326 "Reason" header: ``Reason: Q.850 ;cause=N ;text="…"``.
# Carriers and PBXs attach this to BYE / CANCEL / 4xx-6xx responses to
# explain *why* a call leg dropped — essential for the caller's dashboard
# to distinguish "user rejected" from "no circuits" from "normal hangup".
_BYE_REASON_RE = re.compile(
    r'^\s*Reason\s*:\s*Q\.850\s*;\s*cause\s*=\s*(\d+)(?:\s*;\s*text\s*=\s*"([^"]*)")?',
    re.IGNORECASE | re.MULTILINE,
)

# Q.850 cause codes (ITU-T). Only the ones we regularly see are given a
# short canonical text; anything else falls through to the header's own
# ``text=""`` field if present, or a generic "Q.850 cause N" label.
_Q850_CAUSES: dict[int, str] = {
    16: "Normal call clearing",
    17: "User busy",
    18: "No user responding",
    19: "No answer from user",
    21: "Call rejected",
    22: "Number changed",
    27: "Destination out of order",
    28: "Invalid number format",
    31: "Normal, unspecified",
    34: "No circuit or channel available",
    38: "Network out of order",
    41: "Temporary failure",
    42: "Switching equipment congestion",
    47: "Resource unavailable",
    63: "Service or option unavailable",
    88: "Incompatible destination",
}


def parse_bye_reason(raw: str | bytes | None) -> dict[str, Any] | None:
    """Extract ``(cause, text)`` from a BYE's RFC 3326 ``Reason`` header.

    Accepts either the serialized SIP message (str) or its wire bytes.
    Returns a ``{"cause": int, "text": str}`` dict, or ``None`` if no
    ``Reason: Q.850 ;cause=N`` header is present. When the carrier
    omits the ``text=""`` field, a canonical label is looked up from
    :data:`_Q850_CAUSES`; otherwise ``"Q.850 cause N"`` is used so
    callers always get something human-readable.
    """
    if raw is None:
        return None
    if isinstance(raw, bytes):
        try:
            raw = raw.decode("utf-8", errors="replace")
        except Exception:
            return None
    if not isinstance(raw, str):
        return None
    m = _BYE_REASON_RE.search(raw)
    if not m:
        return None
    cause = int(m.group(1))
    text = m.group(2)
    return {
        "cause": cause,
        "text": text or _Q850_CAUSES.get(cause) or f"Q.850 cause {cause}",
    }
