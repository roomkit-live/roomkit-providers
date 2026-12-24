"""NeuTTS Mini speech from Neuphonic's library and a local model."""

from typing import Literal

from pydantic import Field

from ._config import Config
from ._provider import Provider

__all__ = ["NeuTTSConfig", "NeuTTSProvider"]


class NeuTTSConfig(Config, vendor="neutts", extra="forbid"):
    """Choose the language, a voice and the local files.

    The library is the folder of the installed neutts package. The model
    defaults to its copy in the Hugging Face cache. Without a voice, the
    first one of the language speaks. Voices of your own come from a folder
    laid out as the package's.
    """

    library: str = ""
    model: str | None = None
    language: str = "en"
    voice: str | None = None
    voices: str | None = None
    neural_engine: Literal["background", "wait", "off"] = "background"
    threads: int | None = Field(default=None, ge=1, le=65535)
    seed: int | None = Field(default=None, ge=0, le=18446744073709551615)


class NeuTTSProvider(Provider[NeuTTSConfig], config=NeuTTSConfig):
    """Stream mono PCM16 at 24 kHz or return a complete WAV clip."""
