"""A System One server, including NVIDIA Nemotron Decision on vLLM or SGLang."""

from typing import ClassVar

from ._config import Config
from ._provider import Endpoint, Provider

__all__ = ["SystemOneClassifier"]


class _SystemOneConfig(Config, vendor="system_one"):
    adapter: ClassVar[str] = "_borrowed_typesafe.SystemOneClassifier"
    base_url: str | None = None
    model: str | None = None


class SystemOneClassifier(Endpoint, Provider[_SystemOneConfig], config=_SystemOneConfig):
    """A System One server, including NVIDIA Nemotron Decision on vLLM or SGLang."""
