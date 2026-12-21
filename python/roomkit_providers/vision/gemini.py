"""Single-frame vision on the Gemini Developer API."""

from typing import Any

from pydantic import SecretStr

from ._config import Config
from ._provider import RemoteVision

__all__ = ["GeminiVision", "GeminiVisionConfig"]


class GeminiVisionConfig(
    Config, vendor="gemini", stands_for="roomkit.video.vision.gemini.GeminiVisionConfig"
):
    """Generation settings and credentials for a Gemini vision session."""

    api_key: SecretStr = SecretStr("")
    model: str = "gemini-3.8-flash"
    prompt: str = (
        "Describe what you see in this image briefly and precisely. "
        "Include key objects, people, actions, and any visible text."
    )
    max_tokens: int = 1024
    temperature: float = 0.3
    extra_config: dict[str, Any] = {}
    timeout: float = 30.0
    connect_timeout: float = 5.0


class GeminiVision(RemoteVision[GeminiVisionConfig], config=GeminiVisionConfig):
    """Describe a selected frame using a Gemini model."""
