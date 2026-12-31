"""Qwen Audio synthesis on QwenCloud."""

from typing import Literal

from pydantic import Field, SecretStr, field_validator

from ._config import Config
from ._provider import Provider

__all__ = ["QwenAudioTTSConfig", "QwenAudioTTSProvider"]


class QwenAudioTTSConfig(Config, vendor="qwen_audio", extra="forbid"):
    """Speak with a voice of the service or a cloned one.

    ``language`` takes a language, an accent or a dialect, such as ``fr``,
    ``en-gb`` or ``zh-yue``; left out, the voice follows the text.
    ``instructions`` describe the emotion, the tone or the style.
    ``speech_mode="similarity"`` keeps a cloned voice closer to its
    recording. ``smart_normalization`` lets a language model decide how to
    read numbers and units, which delays the first audio.
    """

    api_key: SecretStr = Field(repr=False, exclude=True)
    region: str = Field(default="ap-southeast-1", pattern=r"^[a-z0-9-]+$")
    base_url: str | None = None
    model: str = Field(default="qwen-audio-4-tts", pattern=r"\S")
    voice: str = Field(default="longanhuan_v4", pattern=r"\S")
    language: str | None = Field(default=None, pattern=r"^[A-Za-z0-9-]+$")
    instructions: str | None = Field(default=None, pattern=r"\S", max_length=100)
    sample_rate: Literal[8000, 16000, 22050, 24000, 44100, 48000] = 24000
    speed: float = Field(default=1.0, ge=0.5, le=2)
    pitch: float = Field(default=1.0, ge=0.5, le=2)
    volume: int = Field(default=50, ge=0, le=100)
    speech_mode: Literal["prosody", "similarity"] = "prosody"
    smart_normalization: bool = True
    timeout_s: float = Field(default=30.0, ge=1e-9, le=4294967295)
    connect_timeout_s: float = Field(default=10.0, ge=1e-9, le=4294967295)

    @field_validator("api_key")
    @classmethod
    def _header_key(cls, key: SecretStr) -> SecretStr:
        value = key.get_secret_value()
        if not value or not value.isascii() or not value.isprintable() or " " in value:
            raise ValueError("api_key must contain only visible ASCII characters")
        return key


class QwenAudioTTSProvider(Provider[QwenAudioTTSConfig], config=QwenAudioTTSConfig):
    """Stream complete or incremental text as mono PCM16."""
