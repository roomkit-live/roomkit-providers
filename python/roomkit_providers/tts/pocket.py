"""Local Pocket synthesis using an exported model and prepared voices."""

from pathlib import Path
from typing import Self

from pydantic import Field

from .._speech_runtime import library
from ._config import Config
from ._provider import Provider

__all__ = ["PocketTTSConfig", "PocketTTSProvider"]


class PocketTTSConfig(Config, vendor="pocket", extra="forbid"):
    """Select the folder containing pocket.json and a voice named in it."""

    directory: Path
    voice: str = Field(pattern=r"\S")

    @classmethod
    def from_directory(cls, directory: str | Path, voice: str) -> Self:
        """Select a trusted local export. No files are downloaded."""
        return cls(directory=Path(directory), voice=voice)


class PocketTTSProvider(Provider[PocketTTSConfig], config=PocketTTSConfig):
    """Load the selected CPU export at warmup and reuse it across replies."""

    @staticmethod
    def _runtime(options: Config) -> str:
        return library("sherpa_onnx", "2.0.4", "cpu")
