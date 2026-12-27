"""Qwen Audio Live with hosted reasoning and optional frontend tools."""

from typing import Literal

from pydantic import Field, SecretStr

from ._config import Config
from ._provider import Provider

__all__ = ["QwenLiveConfig", "QwenLiveProvider"]


class QwenLiveConfig(Config, vendor="qwen_live"):
    """Configure duplex audio, the regional endpoint and hosted delegation."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    region: Literal["ap-southeast-1", "cn-beijing"] = "ap-southeast-1"
    base_url: str | None = Field(default=None, repr=False)
    backend_model: str = "qwen4-max"
    backend_instructions: str | None = None
    frontend_tools: bool = False
    turn_gap_s: float = Field(default=0.8, gt=0, allow_inf_nan=False)


class QwenLiveProvider(Provider[QwenLiveConfig], config=QwenLiveConfig):
    """Duplex speech with independent speaker transcripts."""
