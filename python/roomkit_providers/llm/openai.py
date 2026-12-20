"""OpenAI's Chat Completions and Responses, and the servers that speak them
behind a base URL.

    from roomkit_providers.llm.openai import OpenAI, OpenAIConfig

    provider = OpenAI(OpenAIConfig(api_key=..., model="gpt-4o"))

``OpenAI`` is a RoomKit ``AIProvider``: an AI channel takes it as it takes
RoomKit's own OpenAI provider.
"""

from __future__ import annotations

from collections.abc import Awaitable, Callable
from typing import TYPE_CHECKING, Any, Literal, Self

from pydantic import Field, SecretStr, field_validator, model_validator
from pydantic.json_schema import SkipJsonSchema

from ._config import Config
from ._provider import HttpProvider

__all__ = ["OpenAI", "OpenAIConfig"]


class OpenAIConfig(
    Config,
    vendor="openai",
    stands_for="roomkit.providers.openai.OpenAIConfig",
    # The switches a model decides on OpenAI's own endpoint, unless stated.
    decided=("use_max_completion_tokens", "supports_custom_temperature"),
):
    """What an OpenAI provider is configured with.

    Attributes:
        api_key: The key, sent as a bearer token. An empty key sends no
            ``Authorization`` header. ``None`` only beside a
            ``token_source``: a configuration with neither is refused.
        base_url: The endpoint of an OpenAI-compatible server. ``None`` is
            OpenAI's own.
        model: The model to ask. Required, so that an upgrade never changes
            a caller's model.
        max_tokens: The most tokens an answer may hold; ``None`` sends no
            bound, and the endpoint decides.
        timeout: The time, in seconds, an answer may take: for a stream,
            the wait between two reads of it.
        connect_timeout: The time, in seconds, a connection may take.
        max_retries: How many times a request that failed for a passing
            reason is sent again.
        include_stream_usage: Whether a stream is asked for its token
            usage. Set it false for a server that refuses
            ``stream_options``.
        use_max_completion_tokens: Whether the token bound is sent as
            ``max_completion_tokens`` rather than ``max_tokens``. Left
            unset, a modern model on OpenAI's own endpoint decides it.
        supports_custom_temperature: Whether a temperature is sent. Left
            unset, a reasoning model on OpenAI's own endpoint decides it.
        reasoning_effort: The reasoning depth of a reasoning model;
            ``None`` is the model's own.
        default_headers: Headers sent with every request.
        extra_body: Members merged into every request's body, for what a
            server takes beyond OpenAI's schema.
        supports_response_schema: Whether the server honours a JSON schema
            response format; ``None`` is the provider's own answer.
        supports_response_schema_with_tools: Whether the server takes a
            response schema beside tools; ``None`` is the provider's own
            answer.
        supports_reasoning_effort_with_tools: Whether the server takes a
            reasoning effort beside tools, for a model the provider cannot
            know.
        thinking_field: The assistant message member this server reads a
            model's earlier reasoning from; ``None`` sends none back.
        api: The API the provider speaks: ``"chat_completions"`` (``POST
            <base_url>/chat/completions``) or ``"responses"`` (``POST
            <base_url>/responses``, stateless and always streamed). The
            choice is explicit: no failure makes the provider try the other.
        token_source: A host's source of renewable bearer tokens: an async
            callable that returns the token a request sends in place of
            ``api_key``. It is asked on the loop of the call, before each
            request and before each try of one. A source that raises, or
            returns no token (an empty text, or anything but a text), fails
            the request before anything is sent, finally: in the words of a
            ``ProviderError`` it raised, else as "the token source gave no
            token"; the key is never sent in its place. An
            ``Authorization`` among ``default_headers`` replaces the token,
            and the source is then not asked. It is neither serialized nor
            shown.
        tool_namespace: On the Responses API, the namespace the tools are
            declared under, as ``(name, description)``: the name is 1 to 64
            letters, digits, ``_`` or ``-``. Refused on Chat Completions.

    ``repr`` never shows the key, the token source, the value of a default
    header or of a member of ``extra_body``, nor more of a base URL than its
    scheme, its host and its port.
    """

    @classmethod
    def assemblyai_gemma(cls, api_key: SecretStr | str) -> Self:
        """Use AssemblyAI Gemma 4 31B through its Chat Completions gateway."""
        return cls(
            api_key=api_key if isinstance(api_key, SecretStr) else SecretStr(api_key),
            base_url="https://llm-gateway.assemblyai.com/v1",
            model="assemblyai-gemma-4-31b",
            include_stream_usage=False,
        )

    api_key: SecretStr | None = None
    base_url: str | None = None
    model: str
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
    api: Literal["chat_completions", "responses"] = "chat_completions"
    token_source: SkipJsonSchema[Callable[[], Awaitable[str]] | None] = Field(
        default=None, exclude=True, repr=False
    )
    tool_namespace: tuple[str, str] | None = None

    @field_validator("tool_namespace")
    @classmethod
    def _a_namespace_name(cls, value: tuple[str, str] | None) -> tuple[str, str] | None:
        # The words are RoomKit's, and its rule: 1 to 64 of [A-Za-z0-9_-].
        name = "" if value is None else value[0]
        if value is not None and not (
            0 < len(name) <= 64 and all(c.isascii() and (c.isalnum() or c in "_-") for c in name)
        ):
            raise ValueError("tool_namespace name must be 1 to 64 letters, digits, '_' or '-'")
        return value

    @model_validator(mode="after")
    def _a_credential_and_an_api_for_each_setting(self) -> Self:
        # The words are RoomKit's.
        if self.api_key is None and self.token_source is None:
            raise ValueError(f"{type(self).__name__} needs an api_key or a token_source")
        if self.tool_namespace is not None and self.api != "responses":
            raise ValueError('tool_namespace is a Responses setting: set api="responses"')
        return self


if TYPE_CHECKING:
    from roomkit.providers.openai import OpenAIConfig as RoomKitOpenAIConfig

    _Accepted = OpenAIConfig | RoomKitOpenAIConfig
else:
    _Accepted = OpenAIConfig


class OpenAI(HttpProvider[_Accepted], config=OpenAIConfig):
    """OpenAI's Chat Completions and Responses, and the servers that speak
    them behind a base URL, as a RoomKit provider.

    ``config`` is this module's ``OpenAIConfig``, or RoomKit's own, for a
    host that moves from RoomKit's OpenAI provider. It is read once, when
    the provider is built. Pass a trusted
    ``httpx2.AsyncBaseTransport`` as ``transport=`` to handle all requests,
    including redirects and retries, without environment proxies.

    The environment of the process is read then too, and only then, for
    what RoomKit's provider reads there of the host's network: the proxies
    (``HTTP_PROXY``, ``HTTPS_PROXY``, ``ALL_PROXY``, ``NO_PROXY``) and the
    certificate authorities (``SSL_CERT_FILE``, ``SSL_CERT_DIR``, else the
    system's). No key and no URL is read from it.

    Cancelling the task that awaits a call stops its request and closes its
    connection; so does closing a stream, or leaving it unread.
    """
