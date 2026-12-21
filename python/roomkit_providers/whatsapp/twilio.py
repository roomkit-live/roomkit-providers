"""WhatsApp through Twilio's Messages API."""

from __future__ import annotations

from roomkit.models import ProviderResult, RoomEvent
from roomkit.providers.whatsapp import WhatsAppProvider

from ..sms.twilio import TwilioConfig, TwilioSMS, _Accepted
from ..sms.twilio import parse_twilio_webhook as parse_twilio_whatsapp_webhook

__all__ = ["TwilioConfig", "TwilioWhatsApp", "parse_twilio_whatsapp_webhook"]


class _Messages(TwilioSMS):
    def __init__(self, config: _Accepted) -> None:
        self._build(config, {"whatsapp": True})


class TwilioWhatsApp(WhatsAppProvider):
    """Send to WhatsApp numbers with or without the whatsapp: prefix.

    Configure a WhatsApp sender or a messaging service containing one.
    Verify the signature against the public webhook URL before parsing.
    """

    def __init__(self, config: _Accepted) -> None:
        self._messages = _Messages(config)

    @property
    def name(self) -> str:
        return "twilio_whatsapp"

    @property
    def from_number(self) -> str:
        return self._messages.from_number

    async def send(self, event: RoomEvent, to: str) -> ProviderResult:
        self._messages._telemetry = getattr(self, "_telemetry", None)
        return await self._messages.send(event, to)

    def verify_signature(
        self, payload: bytes, signature: str, timestamp: str | None = None, url: str | None = None
    ) -> bool:
        return self._messages.verify_signature(payload, signature, timestamp, url=url)

    async def close(self) -> None:
        await self._messages.close()
