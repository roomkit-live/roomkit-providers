"""Gradium Phonon from a local checkpoint or a RoomKit Assistant download."""

from typing import TYPE_CHECKING

from pydantic import Field

from ._config import Config
from ._provider import Provider

__all__ = ["PhononTTSConfig", "PhononTTSProvider"]


class PhononTTSConfig(Config, vendor="phonon", stands_for="roomkit.voice.tts.PhononTTSConfig"):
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


if TYPE_CHECKING:
    from roomkit.voice.tts import PhononTTSConfig as RoomKitPhononTTSConfig

    _Accepted = PhononTTSConfig | RoomKitPhononTTSConfig
else:
    _Accepted = PhononTTSConfig


class PhononTTSProvider(Provider[_Accepted], config=PhononTTSConfig):
    """Run Phonon locally in Rust with this package's or RoomKit's configuration."""
