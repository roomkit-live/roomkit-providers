"""Local Pocket synthesis using an exported model and prepared voices."""

from pathlib import Path
from typing import ClassVar, Self

from pydantic import Field

from ._config import Config
from ._provider import Provider

__all__ = ["PocketTTSConfig", "PocketTTSProvider"]


class PocketTTSConfig(Config, vendor="pocket", extra="forbid"):
    """Select the folder containing pocket.json and a voice named in it."""

    _runtime: ClassVar[tuple[str, str]] = ("sherpa_onnx", "2.0.4")
    directory: Path
    voice: str = Field(pattern=r"\S")

    @classmethod
    def from_directory(cls, directory: str | Path, voice: str) -> Self:
        """Select a trusted local export. No files are downloaded."""
        return cls(directory=directory, voice=voice)


class PocketTTSProvider(Provider[PocketTTSConfig], config=PocketTTSConfig):
    """Load the selected CPU export at warmup and reuse it across replies."""
