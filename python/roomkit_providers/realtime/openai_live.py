"""Full-duplex GPT-Live sessions with hosted or application reasoning."""

from typing import Any

from pydantic import BaseModel, Field, SecretStr

from ._config import Config
from ._provider import DirectProvider

__all__ = [
    "HostedReasoning",
    "IntegratorReasoning",
    "LiveDelegationPolicy",
    "OpenAILiveConfig",
    "OpenAILiveProvider",
]


class HostedReasoning(BaseModel, extra="forbid", frozen=True):
    """Select the Responses model that handles delegated work."""

    model: str = Field(min_length=1)
    instructions: str | None = None
    reasoning_effort: str | None = None
    max_output_tokens: int | None = Field(default=None, ge=1)
    service_tier: str | None = None
    parallel_tool_calls: bool | None = None
    extra: dict[str, Any] = Field(default_factory=dict, repr=False)


class IntegratorReasoning(BaseModel, extra="forbid", frozen=True):
    """The application answers delegation events."""


class LiveDelegationPolicy(BaseModel, extra="forbid", frozen=True):
    """Guide the live model on when to delegate to its backend."""

    backend_tools: tuple[str, ...] | None = None
    delegate_when: tuple[str, ...] = ()
    do_not_delegate_when: tuple[str, ...] = ()
    guidance: str | None = None


class OpenAILiveConfig(Config, vendor="openai_live"):
    """Select the speech model, reasoning backend and close timeout."""

    api_key: SecretStr = Field(repr=False, exclude=True)
    model: str = "gpt-live-1.1"
    base_url: str | None = Field(default=None, repr=False)
    delegation: HostedReasoning | IntegratorReasoning = Field(default_factory=IntegratorReasoning)
    delegation_policy: LiveDelegationPolicy | None = None
    turn_gap_ms: int = Field(default=800, gt=0)
    close_timeout_s: float = Field(default=5.0, ge=0, allow_inf_nan=False)


class OpenAILiveProvider(DirectProvider[OpenAILiveConfig], config=OpenAILiveConfig):
    """Use GPT-Live with a caller-owned or hosted reasoning backend."""
