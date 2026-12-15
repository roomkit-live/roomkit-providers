"""Gradium Phonon from a local checkpoint or a RoomKit Assistant download."""

from pydantic import Field
from roomkit.voice.tts import PhononTTSConfig as RoomKitPhononTTSConfig

from ._config import Config
from ._provider import Provider

__all__ = ["PhononTTSConfig", "PhononTTSProvider"]


class PhononTTSConfig(Config, vendor="phonon", stands_for=RoomKitPhononTTSConfig):
    """Choose local weights, text normalization and optional voice files.

    A model is a local directory or a cached Gradium name such as phonon-40m-fr.
    Use a registered name, a built-in speaker or a cached catalog entry as voice.
    The catalog defaults to the local Gradium voices.jsonl.
    """

    model: str | None = None
    language: str = "en"
    voice: str | None = None
    voices: dict[str, str] = Field(default_factory=dict)
    catalog: str | None = None
    quant: str | None = "q8"
    temperature: float | None = Field(default=None, ge=0, allow_inf_nan=False)
    duration_delta: float | None = Field(default=None, allow_inf_nan=False)


class PhononTTSProvider(Provider[PhononTTSConfig | RoomKitPhononTTSConfig], config=PhononTTSConfig):
    """Run Phonon locally in Rust with this package's or RoomKit's configuration."""
