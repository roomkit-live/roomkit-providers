"""The package configuration shared by speech recognizers."""

from roomkit_providers.local_models import FromLocalModel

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


class LocalConfig(Config, FromLocalModel, kind=Config._kind):
    """Resolve model paths from the provider catalogue for local recognition."""
