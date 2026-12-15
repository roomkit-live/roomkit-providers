"""Linked-device WhatsApp voice. Opening settings never connects to WhatsApp."""

from .device import Pairing, WhatsAppDevice
from .voice import WhatsAppVoiceBackend

__all__ = ["Pairing", "WhatsAppDevice", "WhatsAppVoiceBackend"]
