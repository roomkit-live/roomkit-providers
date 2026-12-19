"""Chat Completions through Amazon Bedrock Runtime."""

from __future__ import annotations

from collections.abc import Awaitable, Callable
from typing import Any, Literal, Self

from pydantic import Field, SecretStr, model_validator
from pydantic.json_schema import SkipJsonSchema

from ._config import Config
from ._provider import Provider

__all__ = ["Bedrock", "BedrockConfig"]


class BedrockConfig(
    Config,
    vendor="bedrock",
    decided=("max_tokens", "use_max_completion_tokens", "supports_custom_temperature"),
):
    """Use a Bedrock API key or an async source of short-lived bearer tokens.

    Choose a source ``region`` and a model or inference profile ID. For Ergo,
    use ``global.amazon.ergo-1.0`` or ``us.amazon.ergo-1.0``. The profile controls
    where inference may run. A custom ``base_url`` overrides the regional URL.

    Ergo defaults to 8192 completion tokens including reasoning. Explicit
    settings take precedence. A token source replaces the key on each try.
    """

    api_key: SecretStr | None = None
    model: str = Field(min_length=1)
    region: str = Field(pattern=r"^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$", max_length=63)
    base_url: str | None = None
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


class Bedrock(Provider[BedrockConfig], config=BedrockConfig):
    """Chat Completions through Amazon Bedrock Runtime."""
