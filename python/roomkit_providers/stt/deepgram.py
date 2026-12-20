"""Deepgram speech recognition through the native streaming bridge."""

from typing import Literal

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["DeepgramSTTConfig", "DeepgramSTTProvider"]


class DeepgramSTTConfig(Config, vendor="deepgram"):
    """Choose Flux for live turns or Nova-3 for live or recorded speech."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: Literal[
        "nova-3",
        "flux-general-en",
        "flux-general-en-v1.0",
        "flux-general-en-v1.5",
        "flux-general-multi",
        "flux-general-multi-v1.0",
        "flux-general-multi-v1.5",
    ]
    language: str | None = None
    keyterm: list[str] = Field(default_factory=list, repr=False)
    eot_threshold: float | None = Field(default=None, ge=0.5, le=1)
    eot_timeout_ms: int | None = Field(default=None, ge=500, le=60000)
    mip_opt_out: bool = False


class DeepgramSTTProvider(StreamingProvider[DeepgramSTTConfig], config=DeepgramSTTConfig):
    """Use transcribe_stream for Flux. A multilingual hint is optional."""
