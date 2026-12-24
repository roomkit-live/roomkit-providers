"""Gemini recording recognition settings."""

from typing import ClassVar, Self

from pydantic import Field, SecretStr, field_validator, model_validator

from ._config import Config
from ._provider import RecordingProvider

__all__ = ["GeminiSTTConfig", "GeminiSTTProvider"]


class GeminiSTTConfig(Config, vendor="gemini_recording", urls=("base_url",), extra="forbid"):
    """Select a multimodal model or a dedicated Gemini recording recognizer."""

    _service_name: ClassVar[str] = "GeminiSTT"
    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "gemini-3.8-flash"
    language: str | None = None
    diarize: bool = True
    prompt: str | None = Field(default=None, repr=False)
    timeout: float = Field(default=600.0, ge=1e-9, le=2**32 - 1)
    max_inline_bytes: int = Field(default=15 * 1024 * 1024, gt=0)
    connect_timeout: float = Field(default=5.0, ge=1e-9, le=2**32 - 1)
    mode: str = "verbatim"
    custom_vocabulary: list[str] = Field(default_factory=list, repr=False, max_length=1000)
    word_timestamps: bool = True
    speaker_segments: bool = False
    base_url: str = "https://generativelanguage.googleapis.com/v1beta"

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
        if value.lower() not in {"verbatim", "smart"}:
            raise ValueError("mode must be one of verbatim or smart")
        return value.lower()

    @model_validator(mode="after")
    def _check_options(self) -> Self:
        if self.language is not None and not self.language.strip():
            raise ValueError("language must not be blank")
        if self.speaker_segments and not self.diarize:
            raise ValueError("speaker_segments needs diarize")
        if "transcribe-live" in self.model or self.model.endswith("-live"):
            raise ValueError("Use GeminiTranscribeProvider for live transcription")
        if "-transcribe" not in self.model:
            if self.mode == "smart":
                raise ValueError("smart mode needs a dedicated recogniser")
            return self
        if self.prompt:
            raise ValueError("the dedicated recogniser takes no prompt")
        if self.diarize and not self.word_timestamps:
            raise ValueError("diarize needs word_timestamps")
        if self.word_timestamps and (self.mode == "smart" or self.custom_vocabulary):
            raise ValueError(
                "smart mode or custom_vocabulary cannot be combined with diarize or word_timestamps"
            )
        if self.custom_vocabulary and not self.language:
            raise ValueError("custom_vocabulary needs language")
        return self


class GeminiSTTProvider(RecordingProvider[GeminiSTTConfig], config=GeminiSTTConfig):
    """Transcribe recordings with optional speaker turns and word offsets."""
