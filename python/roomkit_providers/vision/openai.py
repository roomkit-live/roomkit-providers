"""Single-frame vision on Chat Completions servers."""

from typing import Literal

from pydantic import SecretStr

from ._config import Config
from ._provider import RemoteVision

__all__ = ["OpenAIVision", "OpenAIVisionConfig"]


class OpenAIVisionConfig(
    Config, vendor="openai", stands_for="roomkit.video.vision.openai.OpenAIVisionConfig"
):
    """The default endpoint is a local Ollama server."""

    api_key: SecretStr = SecretStr("ollama")
    base_url: str = "http://localhost:11434/v1"
    model: str = "qwen3.5"
    prompt: str = (
        "Describe what you see in this image briefly and precisely. "
        "Include key objects, people, actions, and any visible text."
    )
    max_tokens: int = 100
    temperature: float = 0.3
    timeout: float = 30.0
    detail: Literal["low", "high", "auto"] = "low"
    connect_timeout: float = 5.0
    supports_response_schema: bool = True


class OpenAIVision(RemoteVision[OpenAIVisionConfig], config=OpenAIVisionConfig):
    """Describe a selected frame with optional structured output and a trusted transport."""
