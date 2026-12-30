"""Legacy SDK metadata readers preserving original timestamp offsets and raw payloads.

New applications should use the native readers in roomkit_providers.sms.
Those readers normalize timestamps to UTC like the Rust providers.
"""

from __future__ import annotations

from collections.abc import Callable
from dataclasses import replace
from datetime import datetime
from typing import Any

from roomkit.providers.sms import WebhookMeta

from . import sinch, telnyx, twilio, voicemeup

__all__ = [
    "extract_sinch_meta",
    "extract_sms_meta",
    "extract_telnyx_meta",
    "extract_twilio_meta",
    "extract_voicemeup_meta",
]


def _webhook_timestamp(value: object) -> datetime | None:
    """Keep the SDK's original offset or naive time when the engine normalizes to UTC."""
    if not isinstance(value, str):
        return None
    try:
        return datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError:
        return None


def extract_twilio_meta(payload: dict[str, Any]) -> WebhookMeta:
    """Extract normalized metadata from a Twilio webhook."""
    return replace(twilio.extract_twilio_meta(payload), raw=payload)


def extract_sinch_meta(payload: dict[str, Any]) -> WebhookMeta:
    """Extract normalized metadata from a Sinch webhook."""
    return replace(
        sinch.extract_sinch_meta(payload),
        raw=payload,
        timestamp=_webhook_timestamp(payload.get("received_at")),
    )


def extract_telnyx_meta(payload: dict[str, Any]) -> WebhookMeta:
    """Extract normalized metadata from a Telnyx webhook."""
    meta = telnyx.extract_telnyx_meta(payload)
    data = payload.get("data")
    message = data.get("payload") if isinstance(data, dict) else None
    stamp = message.get("received_at") if isinstance(message, dict) else None
    return replace(meta, raw=payload, timestamp=_webhook_timestamp(stamp))


def extract_voicemeup_meta(payload: dict[str, Any]) -> WebhookMeta:
    """Extract normalized metadata from a VoiceMeUp webhook."""
    return replace(
        voicemeup.extract_voicemeup_meta(payload),
        raw=payload,
        timestamp=_webhook_timestamp(payload.get("datetime_transmission")),
    )


_ExtractorFn = Callable[[dict[str, Any]], WebhookMeta]

_EXTRACTORS: dict[str, _ExtractorFn] = {
    "voicemeup": extract_voicemeup_meta,
    "telnyx": extract_telnyx_meta,
    "twilio": extract_twilio_meta,
    "sinch": extract_sinch_meta,
}


def extract_sms_meta(provider: str, payload: dict[str, Any]) -> WebhookMeta:
    """Extract normalized metadata from any supported SMS provider webhook.

    Args:
        provider: Provider name (e.g., "voicemeup", "telnyx").
        payload: Raw webhook payload dictionary.

    Returns:
        Normalized WebhookMeta with provider-agnostic fields.

    Raises:
        ValueError: If the provider is not supported.
    """
    extractor = _EXTRACTORS.get(provider.lower())
    if extractor is None:
        supported = ", ".join(sorted(_EXTRACTORS.keys()))
        raise ValueError(f"Unknown SMS provider: {provider}. Supported: {supported}")
    return extractor(payload)
