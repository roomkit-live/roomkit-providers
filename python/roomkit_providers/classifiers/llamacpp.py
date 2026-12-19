"""Local decision models through a managed llama.cpp server."""

from ._config import Config
from ._provider import ManagedServer, Provider

__all__ = ["LlamaCppClassifier"]


class _LlamaCppConfig(
    Config, vendor="llamacpp", stands_for="roomkit.providers.llamacpp.LlamaCppConfig"
):
    model: str


class LlamaCppClassifier(ManagedServer, Provider[_LlamaCppConfig], config=_LlamaCppConfig):
    """Manage a decision model with a RoomKit or native LlamaCppConfig."""
