"""Rules used only by the retiring SDK clients."""

from __future__ import annotations

import math
import struct
from typing import Any

from roomkit.providers.ai import FinishReason, ProviderError, ToolNameRule
from roomkit.voice.realtime import RealtimeVoiceProvider

from ._text import quoted


class _RealtimeSessionRejectedError(ProviderError, RuntimeError):
    """An explicit setup refusal from the service, with its original wire event."""

    def __init__(
        self,
        message: str,
        *,
        provider: str = "",
        retryable: bool = False,
        event: dict[str, Any] | None = None,
    ) -> None:
        super().__init__(message, provider=provider, retryable=retryable)
        self.event = event


EVENT_INTENT = "event"


def placed_intent(provider: RealtimeVoiceProvider, role: str) -> str:
    """The intent *provider* takes *role* as: the ``"event"`` intent where
    its wire takes information (:attr:`RealtimeVoiceProvider.event_role`),
    any other intent as it is (RFC §12.4)."""
    return provider.event_role if role == EVENT_INTENT else role


LINE_LIMIT = 2000


def say_line_instruction(line: str) -> str:
    """Phrase an ``assistant`` line as an instruction to say it (RFC §12.4).

    For a provider with no primitive that makes the agent speak a given text:
    the line reaches the model as a direction, never as something the user
    said, which the model would answer. The line is quoted (RFC §6.4): it
    cannot end the quote and add to the direction.
    """
    return f"Say this to the user now, as your next words, then listen: {quoted(line, LINE_LIMIT)}"


OPENAI_TOOL_NAMES = ToolNameRule("openai", r"[A-Za-z0-9_-]{1,128}")


_MALFORMED_CALL_FINISH_REASONS = frozenset(
    {FinishReason.MALFORMED_CALL, FinishReason.UNEXPECTED_CALL}
)


MALFORMED_CALL_NUDGE = (
    "Your last tool call could not be parsed, so it did not run. Call the tool "
    "again with arguments that are valid JSON matching its parameters, or answer "
    "in plain text."
)


def is_malformed_call(finish_reason: FinishReason | None) -> bool:
    """Whether a response ended on a tool call its provider would not hand
    over: one it could not parse, or one to a tool the request did not enable."""
    return finish_reason in _MALFORMED_CALL_FINISH_REASONS


def pcm16_energy(data: bytes) -> int:
    """Sum of the squared samples of 16-bit little-endian PCM.

    Standard library only, for the paths a base install runs per frame: a
    base install has no NumPy. A trailing odd byte is ignored.
    ``math.sumprod`` keeps the sum an exact int at about half the cost of a
    generator. NumPy is faster on all but the smallest frames (an int64 dot
    from about 60 samples), so the paths whose extras bring it keep it.
    """
    samples = struct.unpack_from(f"<{len(data) // 2}h", data)
    # Int inputs give an exact int; the stubs only know the float signature.
    return int(math.sumprod(samples, samples))


def pcm16_has_activity(data: bytes) -> bool:
    """Whether PCM16 exceeds -60 dBFS, without requiring voice/DSP extras.

    This detects output activity, not speech. G.711 decoded silence may be
    nonzero (+/-8); transport samples must still be forwarded and recorded.
    Compare mean-square energy to avoid a square root on each small chunk.
    """
    count = len(data) // 2
    return count > 0 and pcm16_energy(data) > count * (32768 * 0.001) ** 2
