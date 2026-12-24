"""Gemini Live captions and timed recording transcripts."""

from ._transcript import Transcript as GeminiTranscript
from ._transcript import TranscriptSegment as GeminiTranscriptSegment
from ._transcript import TranscriptWord as GeminiTranscriptWord
from .gemini_recording import GeminiSTTConfig, GeminiSTTProvider
from .gemini_transcribe import GeminiTranscribeConfig, GeminiTranscribeProvider

__all__ = [
    "GeminiSTTConfig",
    "GeminiSTTProvider",
    "GeminiTranscribeConfig",
    "GeminiTranscribeProvider",
    "GeminiTranscript",
    "GeminiTranscriptSegment",
    "GeminiTranscriptWord",
]

RECOGNISER_MODELS = ("gemini-3.5-transcribe", "gemini-transcribe-1")
SUPPORTED_MIME_TYPES = frozenset(
    f"audio/{kind}"
    for kind in "wav mp3 aiff aac ogg flac mpeg m4a l16 s16le opus alaw mulaw".split()
)


def is_recogniser(model: str) -> bool:
    """Identify a dedicated recording model, excluding Live model IDs."""
    return "-transcribe" in model and "transcribe-live" not in model and not model.endswith("-live")
