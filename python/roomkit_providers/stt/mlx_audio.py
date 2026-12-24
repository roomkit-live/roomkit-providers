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
    word_timestamps: bool = False
    max_tokens: int
    timeout_seconds: int


class MLXAudioSTTProvider(WorkerProvider[_MLXAudioConfig], config=_MLXAudioConfig):
    """Transcribe complete mono 16 kHz PCM16 passages in an isolated MLX process.

    Use a local model directory and the absolute path of an interpreter with
    mlx-audio installed. VoiceChannel can replay partial audio for live previews
    when a local VAD supplies the end of each utterance. With word_timestamps=True,
    words include word, start and end in seconds relative to the passage.
    """
