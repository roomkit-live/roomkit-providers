"""RoomKit video adapter for the native Apple Vision provider."""

from ._config import Config
from ._provider import Provider

__all__ = ["AppleVisionOCR"]


class _AppleVisionConfig(Config, vendor="apple"):
    """On-device recognition uses the platform defaults."""


class AppleVisionOCR(Provider[_AppleVisionConfig], config=_AppleVisionConfig):
    """Recognize a selected RGB frame. Rectangles use top-left pixel coordinates."""
