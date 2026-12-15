"""Linked-device WhatsApp text and voice. Opening settings never connects to WhatsApp."""

from .device import Pairing, WhatsAppDevice
from .text import WhatsAppPersonalProvider, WhatsAppPersonalSourceProvider
from .voice import WhatsAppVoiceBackend

__all__ = [
    "Pairing",
    "WhatsAppDevice",
    "WhatsAppPersonalProvider",
    "WhatsAppPersonalSourceProvider",
    "WhatsAppVoiceBackend",
]
