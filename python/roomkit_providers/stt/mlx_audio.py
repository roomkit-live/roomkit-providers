"""Local MLX Audio recognition for Cohere Transcribe 2 and Nano."""

from typing import Literal

from ._config import Config
from ._provider import WorkerProvider

__all__ = ["MLXAudioSTTProvider"]


class _MLXAudioConfig(Config, vendor="mlx_audio"):
    model_dir: str
    python_executable: str
    language: str
    transcript_mode: Literal["clean", "verbatim"]
    max_tokens: int
    timeout_seconds: int


class MLXAudioSTTProvider(WorkerProvider[_MLXAudioConfig], config=_MLXAudioConfig):
    """Transcribe complete mono 16 kHz PCM16 passages in an isolated MLX process.

    Use a local model directory and the absolute path of an interpreter with
    mlx-audio installed. RoomKit's StreamingSTTAdapter can supply live previews.
    """
