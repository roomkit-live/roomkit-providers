"""Microsoft Azure MAI streaming transcription."""

from typing import ClassVar
from urllib.parse import urlsplit

from pydantic import Field, SecretStr, field_validator

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["AzureMAISTTConfig", "AzureMAISTTProvider"]


class AzureMAISTTConfig(Config, vendor="azure_mai", urls=("endpoint",), extra="forbid"):
    """Select a Foundry deployment and an optional language hint for each utterance."""

    _service_name: ClassVar[str] = "AzureMAISTT"
    endpoint: str = Field(repr=False)
    api_key: SecretStr = Field(repr=False, exclude=True)
    deployment: str = "MAI-Transcribe-2-Streaming"
    language: str | None = None
    handshake_timeout_s: float = Field(default=10.0, ge=1e-9, le=2**32 - 1)
    final_timeout_s: float = Field(default=10.0, ge=1e-9, le=2**32 - 1)

    @field_validator("endpoint")
    @classmethod
    def _endpoint(cls, value: str) -> str:
        try:
            parts = urlsplit(value.strip())
            host = parts.hostname
            _ = parts.port
        except ValueError:
            raise ValueError("Invalid Foundry resource URL") from None
        if (
            parts.scheme not in ("http", "https", "ws", "wss")
            or not host
            or parts.username is not None
            or parts.password is not None
        ):
            raise ValueError("Expected a Foundry resource URL")
        if parts.scheme in ("http", "ws") and host not in ("localhost", "127.0.0.1", "::1"):
            raise ValueError("Use https for a remote resource")
        if parts.path.rstrip("/") not in ("", "/mai/v1/realtime"):
            raise ValueError("Expected the resource root or MAI realtime path")
        return value.strip()

    @field_validator("api_key")
    @classmethod
    def _header_key(cls, key: SecretStr) -> SecretStr:
        value = key.get_secret_value()
        if not value:
            raise ValueError("api_key is required")
        if not value.isascii() or not value.isprintable() or " " in value:
            raise ValueError("api_key contains non-ASCII characters or whitespace")
        return key

    @field_validator("deployment")
    @classmethod
    def _deployment(cls, value: str) -> str:
        if not value.strip():
            raise ValueError("deployment must not be blank")
        return value

    @field_validator("language")
    @classmethod
    def _language(cls, value: str | None) -> str | None:
        if (
            value is not None
            and value.strip().replace("_", "-").partition("-")[0].lower()
            not in cls.supported_languages()
        ):
            raise ValueError("MAI-Transcribe does not support this language")
        return value


class AzureMAISTTProvider(StreamingProvider[AzureMAISTTConfig], config=AzureMAISTTConfig):
    """Stream PCM with local turn boundaries, or transcribe a complete PCM recording."""
