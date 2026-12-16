"""A System One server, including NVIDIA Nemotron Decision on vLLM or SGLang."""

from typing import ClassVar

from roomkit.classifiers import SystemOneClassifier as RoomKitSystemOneClassifier

from ._config import Config
from ._provider import Endpoint, Provider

__all__ = ["SystemOneClassifier"]


class _SystemOneConfig(Config, vendor="system_one"):
    sdk: ClassVar[type] = RoomKitSystemOneClassifier
    base_url: str | None = None
    model: str | None = None


class SystemOneClassifier(Endpoint, Provider[_SystemOneConfig], config=_SystemOneConfig):
    """A System One server, including NVIDIA Nemotron Decision on vLLM or SGLang."""
