"""OpenAI Decisions. Pass input messages to classify_content."""

from typing import ClassVar

from ._config import Config
from ._provider import Multimodal, Provider

__all__ = ["OpenAIClassifier"]


class _OpenAIConfig(Config, vendor="openai"):
    adapter: ClassVar[str] = "_borrowed_openai.OpenAIClassifier"
    model: str | None = "gpt-6-luna"


class OpenAIClassifier(Multimodal, Provider[_OpenAIConfig], config=_OpenAIConfig):
    """OpenAI Decisions. Pass input messages to classify_content."""
