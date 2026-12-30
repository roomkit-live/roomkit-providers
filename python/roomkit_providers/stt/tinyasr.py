"""Embedded speech recognition with TinyASR."""

from ._config import Config
from ._provider import PackProvider

__all__ = ["TinyAsrSTTProvider"]


class _TinyAsrConfig(Config, vendor="tinyasr"):
    model_path: str
    language: str
    threads: int


class TinyAsrSTTProvider(PackProvider[_TinyAsrConfig], config=_TinyAsrConfig):
    """Transcribe mono 16 kHz PCM16 on CPU with a pack of TinyASR languages.

    ``model_path`` is a decompressed ``.tzf`` pack, with ``silero_vad.onnx`` in
    the same directory. It loads once on warmup or first speech. The recognizer
    does not detect the language: name one that the pack holds, here or for one
    call. RoomKit can replay prefixes for previews.
    """
