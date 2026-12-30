"""Embedded speech recognition with the installed Vosk library."""

from ._config import Config
from ._provider import PhraseProvider

__all__ = ["VoskSTTProvider"]


class _VoskConfig(Config, vendor="vosk"):
    model_dir: str
    phrases: list[str]
    min_confidence: float


class VoskSTTProvider(PhraseProvider[_VoskConfig], config=_VoskConfig):
    """Recognize mono 16 kHz PCM16 on CPU as it comes, with a Vosk model.

    ``model_dir`` is the folder of an extracted model, which loads once on
    warmup or first speech. With ``phrases``, anything else is heard as nothing:
    a small model is needed, and must know their words. ``min_confidence``, from
    0 to 1, drops what Vosk is less sure of.
    """
