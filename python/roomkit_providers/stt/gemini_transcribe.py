"""Gemini streaming recognition settings."""

from typing import ClassVar

from pydantic import Field, SecretStr, field_validator

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["GeminiTranscribeConfig", "GeminiTranscribeProvider"]


class GeminiTranscribeConfig(
    Config, vendor="gemini_transcribe", urls=("base_url",), extra="forbid"
):
    """Configure streaming recognition. Omit language codes for detection."""

    _service_name: ClassVar[str] = "GeminiTranscribe"
    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "gemini-3.5-transcribe-live"
    language_codes: list[str] = Field(default_factory=list)
    custom_vocabulary: list[str] = Field(default_factory=list, repr=False, max_length=1000)
    mode: str = "VERBATIM"
    timeout: float = Field(default=60.0, ge=1e-9, le=2**32 - 1)
    connect_timeout: float = Field(default=5.0, ge=1e-9, le=2**32 - 1)
    base_url: str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"

    @field_validator("api_key")
    @classmethod
    def _credential(cls, key: SecretStr) -> SecretStr:
        text = key.get_secret_value()
        if not text or not text.isascii() or not text.isprintable() or " " in text:
            raise ValueError("api_key must not be empty or contain whitespace")
        return key

    @field_validator("model")
    @classmethod
    def _model(cls, name: str) -> str:
        if not name.strip() or "/" in name:
            raise ValueError("model must not be empty or contain a slash")
        return name

    @field_validator("mode")
    @classmethod
    def _mode(cls, value: str) -> str:
        if value.upper() not in {"VERBATIM", "SMART"}:
            raise ValueError("mode must be one of VERBATIM or SMART")
        return value.upper()


class GeminiTranscribeProvider(
    StreamingProvider[GeminiTranscribeConfig], config=GeminiTranscribeConfig
):
    """Transcribe mono PCM16 in a Gemini Live session."""
