"""Local decision models through a managed llama.cpp server."""

from roomkit.providers.llamacpp import LlamaCppConfig as RoomKitLlamaCppConfig

from ._config import Config
from ._provider import ManagedServer, Provider

__all__ = ["LlamaCppClassifier"]


class _LlamaCppConfig(Config, vendor="llamacpp", stands_for=RoomKitLlamaCppConfig):
    model: str


class LlamaCppClassifier(ManagedServer, Provider[_LlamaCppConfig], config=_LlamaCppConfig):
    """Manage a decision model with a RoomKit or native LlamaCppConfig."""
