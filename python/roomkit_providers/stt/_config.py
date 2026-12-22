"""The package configuration shared by speech recognizers."""

from .. import _native, _process
from ..llm._config import Config as _BaseConfig

__all__ = ["Config"]


class Config(_BaseConfig, kind=_BaseConfig._kind):
    """Settings for a speech recognition backend."""

    @classmethod
    def supported_languages(cls) -> frozenset[str]:
        """Accepted language hints when the recognizer lists a fixed set."""
        _process.enter()
        return frozenset(_native.SttRecognizer.languages(cls._vendor))
