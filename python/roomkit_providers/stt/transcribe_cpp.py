"""Embedded speech recognition with transcribe.cpp."""

from typing import Literal

from ._config import Config
from ._provider import EmbeddedProvider

__all__ = ["TranscribeCppSTTProvider"]


class _TranscribeCppConfig(Config, vendor="transcribe_cpp"):
    model_path: str
    backend: Literal["auto", "cpu", "vulkan", "metal", "cuda"]
    language: str
    transcript_mode: Literal["clean", "verbatim"]


class TranscribeCppSTTProvider(EmbeddedProvider[_TranscribeCppConfig], config=_TranscribeCppConfig):
    """Transcribe mono 16 kHz PCM16 with a local Cohere Transcribe 2 or Nano GGUF.

    The embedded engine loads once on warmup or first speech. Automatic device
    selection allows CPU fallback. A named backend must be present in the build
    and available on this machine. RoomKit can replay prefixes for previews.
    """
