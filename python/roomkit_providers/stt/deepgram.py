"""Deepgram speech recognition through the native streaming bridge."""

from typing import Annotated, ClassVar

from pydantic import Field, SecretStr, StrictBool, ValidationInfo, field_validator

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["DeepgramSTTConfig", "DeepgramSTTProvider"]


class DeepgramSTTConfig(Config, vendor="deepgram", extra="forbid"):
    """Nova defaults to English. Flux streams turns with an optional language hint."""

    _service_name: ClassVar[str] = "DeepgramSTT"
    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = Field(default="nova-2", min_length=1)
    language: str | None = Field(default=None, validate_default=True)
    version: str | None = None
    punctuate: bool = True
    smart_format: bool = True
    numerals: bool = False
    dictation: bool = False
    profanity_filter: bool = False
    redact: list[str] | None = Field(default=None, repr=False)
    replace: list[str] | None = Field(default=None, repr=False)
    detect_entities: bool = False
    diarize: bool = False
    diarize_model: str | None = Field(default=None, min_length=1)
    filler_words: bool = False
    multichannel: bool = False
    keywords: list[str] = Field(default_factory=list, repr=False)
    keyterm: list[str] = Field(default_factory=list, repr=False)
    search: list[str] = Field(default_factory=list, repr=False)
    interim_results: bool = True
    endpointing: Annotated[int, Field(strict=True, ge=0)] | StrictBool = 300
    utterance_end_ms: int | None = Field(default=None, ge=0)
    vad_events: bool = True
    eot_threshold: float | None = Field(default=None, ge=0.5, le=1)
    eot_timeout_ms: int | None = Field(default=None, ge=500, le=60000)
    tag: str | None = Field(default=None, repr=False)
    extra: list[str] = Field(default_factory=list, repr=False)
    mip_opt_out: bool = False

    @field_validator("api_key")
    @classmethod
    def _header_key(cls, key: SecretStr) -> SecretStr:
        raw = key.get_secret_value()
        if not raw or not raw.isascii() or not raw.isprintable() or " " in raw:
            raise ValueError("api_key must contain only visible ASCII characters")
        return key

    @field_validator("language")
    @classmethod
    def _language(cls, value: str | None, info: ValidationInfo) -> str | None:
        if value is None and not info.data.get("model", "").startswith("flux-"):
            return "en"
        return value

    @field_validator("diarize_model")
    @classmethod
    def _diarization(cls, value: str | None, info: ValidationInfo) -> str | None:
        if value is not None and info.data.get("diarize"):
            raise ValueError("diarize and diarize_model are exclusive")
        return value


class DeepgramSTTProvider(StreamingProvider[DeepgramSTTConfig], config=DeepgramSTTConfig):
    """Transcribe PCM or remote recordings with Nova, or stream turns with Flux."""
