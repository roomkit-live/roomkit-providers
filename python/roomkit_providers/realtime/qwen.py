"""Qwen Audio Live with hosted reasoning and optional frontend tools."""

from typing import Literal, Self

from pydantic import Field, SecretStr, model_validator

from ._config import Config
from ._provider import Provider

__all__ = ["QwenLiveConfig", "QwenLiveProvider"]


class QwenLiveConfig(Config, vendor="qwen_live"):
    """Configure duplex audio, the regional endpoint and hosted delegation.

    Set ``backend_model`` to ``None`` to leave every answer to the voice model.
    A session's system prompt replaces the service's own prompt, so
    ``delegation_policy`` is added after it: the service's policy by default,
    nothing for an empty text. ``idle_timeout_s`` puts a silent session on
    standby, billed at a lower rate, until the caller speaks.
    """

    api_key: SecretStr = Field(repr=False, exclude=True)
    region: Literal["ap-southeast-1", "cn-beijing"] = "ap-southeast-1"
    base_url: str | None = Field(default=None, repr=False)
    model: Literal["qwen-audio-4-live", "qwen-audio-3.1-live"] = "qwen-audio-4-live"
    backend_model: str | None = Field(default="qwen4-max", pattern=r"\S")
    backend_instructions: str | None = None
    delegation_policy: str | None = None
    frontend_tools: bool = False
    idle_timeout_s: int | None = Field(default=None, ge=5, le=60)
    wake_threshold: float = Field(default=0.5, ge=0, le=1, allow_inf_nan=False)
    turn_gap_s: float = Field(default=0.8, gt=0, allow_inf_nan=False)

    @model_validator(mode="after")
    def _model_settings(self) -> Self:
        if self.model == "qwen-audio-3.1-live" and (
            self.backend_model is None or self.idle_timeout_s is not None
        ):
            raise ValueError(
                "qwen-audio-3.1-live requires a hosted model and has no standby. "
                "Use qwen-audio-4-live."
            )
        return self


class QwenLiveProvider(Provider[QwenLiveConfig], config=QwenLiveConfig):
    """Duplex speech with independent speaker transcripts."""
