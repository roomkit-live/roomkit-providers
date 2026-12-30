"""Wake phrases chosen at run time, on weights that allow commercial use."""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING, Self

from roomkit.voice import WakeWordDetection, WakeWordDetector

from roomkit_providers._native import _WakeWordDetector
from roomkit_providers.local_models import local_model_dir

from ._matching import parse_phrase

if TYPE_CHECKING:
    from roomkit.voice import AudioFrame


@dataclass(frozen=True)
class TinyAsrWakeWordConfig:
    """Sensitivity of the wake phrase detector.

    Attributes:
        max_distance: Largest accepted difference in sound, as a fraction of the
            phrase. Raise it to accept looser pronunciations, at the cost of
            more false wakes.
        boost: How strongly recognition favors the phrases. Zero turns this off.
    """

    max_distance: float = 0.125
    boost: float = 3.0

    def __post_init__(self) -> None:
        if not 0 <= self.max_distance < 1:
            raise ValueError("the wake word distance must be at least 0 and below 1")
        if not 0 <= self.boost <= 10:
            raise ValueError("the wake word boost must be between 0 and 10")


class TinyAsrWakeWordDetector(WakeWordDetector):
    """Local detector of French wake phrases on the TinyASR recognizer.

    Voice activity detection runs all the time. Recognition runs on speech alone,
    on one CPU core, and the sound of the words is compared with each phrase.
    Frames are mono or stereo PCM16 at any rate. Build it with :meth:`french`.
    """

    def __init__(self, native: _WakeWordDetector) -> None:
        self._native = native

    @classmethod
    def french(
        cls,
        phrases: Sequence[str],
        config: TinyAsrWakeWordConfig | None = None,
        *,
        directory: str | Path | None = None,
    ) -> Self:
        """Listen for these phrases with the French and German pack.

        Args:
            phrases: Each in two words or more, preferably.
            config: The sensitivity.
            directory: Where ``fr-de.tzf`` and ``silero_vad.onnx`` are. By default, the
                model ``python -m roomkit_providers.local_models download
                tinyasr-fr-de`` installed.

        Raises:
            ValueError: No phrase, one that is too short or holds anything but
                words, or model files that cannot be read.
            ModelNotDownloadedError: The model is not downloaded.
        """
        if isinstance(phrases, str):
            raise TypeError("phrases is a list of phrases")
        config = config or TinyAsrWakeWordConfig()
        files = local_model_dir("tinyasr-fr-de") if directory is None else Path(directory)
        return cls(_WakeWordDetector(files, list(phrases), config.max_distance, config.boost))

    @staticmethod
    def validate_phrase(phrase: str) -> str:
        """The phrase as it is listened for. It loads no model.

        Raises:
            ValueError: The phrase is too short or holds anything but words.
        """
        return parse_phrase(phrase).text

    @property
    def name(self) -> str:
        return "TinyAsrWakeWord"

    def process(self, frame: AudioFrame, stream: str) -> WakeWordDetection | None:
        heard = self._native.process(
            frame.data, frame.sample_rate, frame.channels, frame.sample_width, stream
        )
        if heard is None:
            return None
        phrase, confidence, elapsed_ms = heard
        return WakeWordDetection(phrase=phrase, elapsed_ms=elapsed_ms, confidence=confidence)

    def reset(self, stream: str) -> None:
        self._native.reset(stream)

    def close(self) -> None:
        self._native.close()
