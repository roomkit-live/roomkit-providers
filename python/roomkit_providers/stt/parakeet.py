"""Speaker-conditioned local recognition with the Rust Multitalker TDT provider."""

from ._config import Config
from ._provider import Provider

__all__ = ["ParakeetMultitalkerSTTProvider"]


class _ParakeetConfig(Config, vendor="parakeet"):
    """Paths to the Multitalker TDT export and the Sortformer diarizer."""

    model_dir: str
    diarizer_path: str


class ParakeetMultitalkerSTTProvider(Provider[_ParakeetConfig], config=_ParakeetConfig):
    """Transcribe mixed mono speech locally, keeping speaker labels per binding."""
