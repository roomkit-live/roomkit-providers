"""Muse Video 2, multimodal Responses and SAM 3.1."""

from __future__ import annotations

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["MetaMedia", "MetaMediaConfig"]


class MetaMediaConfig(Config, vendor="meta"):
    """Connection settings and default model for media understanding."""

    model: str = "muse-ember-1.1"
    api_key: SecretStr = Field(repr=False, exclude=True)
    base_url: str = Field(default="https://api.meta.ai/v1", repr=False)
    timeout_s: int = Field(default=120, gt=0)


class MetaMedia(Provider[MetaMediaConfig], config=MetaMediaConfig):
    """Share one connection pool for video jobs, media questions and SAM 3.1."""
