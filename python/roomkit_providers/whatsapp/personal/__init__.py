"""Linked-device WhatsApp text and voice. Opening settings never connects to WhatsApp."""

from .device import (
    Pairing,
    WhatsAppDevice,
    WhatsAppGroup,
    WhatsAppGroupMetadata,
    WhatsAppGroupParticipant,
)
from .text import WhatsAppPersonalProvider, WhatsAppPersonalSourceProvider
from .voice import WhatsAppVoiceBackend

__all__ = [
    "Pairing",
    "WhatsAppDevice",
    "WhatsAppGroup",
    "WhatsAppGroupMetadata",
    "WhatsAppGroupParticipant",
    "WhatsAppPersonalProvider",
    "WhatsAppPersonalSourceProvider",
    "WhatsAppVoiceBackend",
]
