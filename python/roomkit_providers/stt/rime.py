"""Rime recognition of individual utterances over WebSocket."""

from typing import ClassVar, Literal

from pydantic import Field, SecretStr, field_validator

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["RimeSTTConfig", "RimeSTTProvider"]


class RimeSTTConfig(Config, vendor="rime", urls=("websocket_url",), extra="forbid"):
    """Use a language tag or auto to let the server identify the spoken language."""

    _service_name: ClassVar[str] = "RimeSTT"
    api_key: SecretStr = Field(repr=False, exclude=True)
    language: str = Field(default="en", min_length=1)
    mode: Literal["written", "verbatim", "tagged"] = "written"
    context_terms: list[str] = Field(default_factory=list, repr=False)
    websocket_url: str = "wss://stt.api.rime.ai/ws"
    timeout_s: float = Field(default=120.0, ge=1e-9, le=120)
    connect_timeout_s: float = Field(default=10.0, ge=1e-9, le=2**32 - 1)
    final_timeout_s: float = Field(default=10.0, ge=1e-9, le=2**32 - 1)

    @field_validator("api_key")
    @classmethod
    def _header_key(cls, key: SecretStr) -> SecretStr:
        value = key.get_secret_value()
        if not value or not value.isascii() or not value.isprintable() or " " in value:
            raise ValueError("api_key must contain only visible ASCII characters")
        return key

    @field_validator("context_terms")
    @classmethod
    def _terms(cls, terms: list[str]) -> list[str]:
        if any(not term.strip() for term in terms) or len(", ".join(terms).encode()) > 1024:
            raise ValueError("context_terms must be nonempty phrases within 1024 UTF-8 bytes")
        return terms


class RimeSTTProvider(StreamingProvider[RimeSTTConfig], config=RimeSTTConfig):
    """Transcribe one utterance with revised partials and a single final result."""
