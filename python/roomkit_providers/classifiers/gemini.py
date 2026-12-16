"""Gemini Decision 2. Pass Gemini content blocks to classify_content."""

from typing import ClassVar

from roomkit.classifiers import GeminiClassifier as RoomKitGeminiClassifier

from ._config import Config
from ._provider import Multimodal, Provider

__all__ = ["GeminiClassifier"]


class _GeminiConfig(Config, vendor="gemini"):
    sdk: ClassVar[type] = RoomKitGeminiClassifier
    model: str | None = "gemini-decision-2"


class GeminiClassifier(Multimodal, Provider[_GeminiConfig], config=_GeminiConfig):
    """Gemini Decision 2. Pass Gemini content blocks to classify_content."""
