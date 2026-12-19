"""Chat Completions through Vercel AI Gateway."""

from __future__ import annotations

from collections.abc import Awaitable, Callable
from typing import Any, Literal, Self

from pydantic import Field, SecretStr, model_validator
from pydantic.json_schema import SkipJsonSchema

from ._config import Config
from ._provider import Provider

__all__ = ["Vercel", "VercelConfig"]


class VercelConfig(
    Config,
    vendor="vercel",
    decided=("max_tokens", "use_max_completion_tokens", "supports_custom_temperature"),
):
    """Use a gateway model ID such as ``amazon/ergo-1.0`` and a Vercel key.

    ``only`` restricts the providers eligible for a request. ``order`` sets
    a preference. Both are merged into ``extra_body.providerOptions.gateway``.
    A duplicate setting is refused. Set ``only=["bedrock"]`` to require Bedrock.

    Ergo defaults to 8192 completion tokens including reasoning. Explicit
    settings take precedence. A token source replaces the key on each try.
    """

    api_key: SecretStr | None = None
    model: str = Field(min_length=1)
    base_url: str = "https://ai-gateway.vercel.sh/v1"
    only: list[str] | None = Field(default=None, min_length=1)
    order: list[str] | None = Field(default=None, min_length=1)
    max_tokens: int | None = 1024
    timeout: float = 30.0
    connect_timeout: float = 5.0
    max_retries: int = 0
    include_stream_usage: bool = True
    use_max_completion_tokens: bool = False
    supports_custom_temperature: bool = True
    reasoning_effort: str | None = None
    default_headers: dict[str, str] | None = None
    extra_body: dict[str, Any] | None = None
    supports_response_schema: bool | None = None
    supports_response_schema_with_tools: bool | None = None
    supports_reasoning_effort_with_tools: bool | None = None
    thinking_field: str | None = None
    api: Literal["chat_completions"] = "chat_completions"
    token_source: SkipJsonSchema[Callable[[], Awaitable[str]] | None] = Field(
        default=None, exclude=True, repr=False
    )

    @model_validator(mode="after")
    def _credential(self) -> Self:
        if self.api_key is None and self.token_source is None:
            raise ValueError(f"{type(self).__name__} needs an api_key or a token_source")
        return self


class Vercel(Provider[VercelConfig], config=VercelConfig):
    """Chat Completions through Vercel AI Gateway."""
