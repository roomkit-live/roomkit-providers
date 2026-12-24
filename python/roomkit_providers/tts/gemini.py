"""Gemini speech synthesis via the Developer API."""

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

GEMINI_TTS_MODELS: tuple[str, ...] = (
    "gemini-3.8-flash-tts",
    "gemini-3.8-flash-lite-tts",
    "gemini-3.1-flash-tts-preview",
    "gemini-2.5-flash-preview-tts",
    "gemini-2.5-pro-preview-tts",
)

OUTPUT_SAMPLE_RATE = 24000


class GeminiTTSConfig(Config, vendor="gemini", urls=("base_url",), extra="forbid"):
    """Model, preset or custom voice and optional delivery instructions."""

    api_key: SecretStr = Field(exclude=True, repr=False, min_length=1)
    model: str = Field(default="gemini-3.8-flash-tts", pattern=r"\S")
    voice: str = Field(default="Kore", pattern=r"\S", repr=False)
    language: str | None = Field(default=None, pattern=r"\S")
    style_prompt: str | None = None
    base_url: str = "https://generativelanguage.googleapis.com/v1beta"
    timeout: float = Field(default=120, gt=0, le=4294967295)
    connect_timeout: float = Field(default=5, gt=0, le=4294967295)


class GeminiTTSProvider(Provider[GeminiTTSConfig], config=GeminiTTSConfig):
    """Render a WAV, stream PCM or supply a script with two distinct voices."""
