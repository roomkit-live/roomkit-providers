"""Local Glimmer 1.5 with a separately managed Muse Inference server."""

from __future__ import annotations

from typing import Literal

from pydantic import Field

from ._config import Config
from ._provider import Provider

__all__ = ["MuseInference", "MuseInferenceConfig"]


class MuseInferenceConfig(Config, vendor="muse_inference"):
    """Use the served model ID. Enable vision only with a vision checkpoint."""

    model: str = "glimmer_1_5"
    base_url: str = "http://127.0.0.1:8000/v1"
    vision: bool = False
    reasoning_effort: Literal["low", "medium", "high", "xhigh"] = "low"
    max_tokens: int = Field(default=4096, gt=0)
    timeout_s: int = Field(default=120, gt=0)


class MuseInference(Provider[MuseInferenceConfig], config=MuseInferenceConfig):
    """Stream text and tool calls from Glimmer. An off request selects low effort."""
