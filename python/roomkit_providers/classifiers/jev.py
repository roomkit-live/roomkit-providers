"""TypeSafe Jev with the configured model or the service default."""

from typing import ClassVar

from roomkit.classifiers import JevClassifier as RoomKitJevClassifier

from ._config import Config
from ._provider import Provider

__all__ = ["JevClassifier"]


class _JevConfig(Config, vendor="jev"):
    sdk: ClassVar[type] = RoomKitJevClassifier
    model: str | None = None


class JevClassifier(Provider[_JevConfig], config=_JevConfig):
    """TypeSafe Jev with the configured model or the service default."""
