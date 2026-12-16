"""On-device chat with the embedded Uzu engine."""

from pydantic import Field, field_validator

from ._config import Config
from ._provider import ManagedModel, ModelLibrary, Provider

__all__ = ["ManagedModel", "Uzu", "UzuConfig"]


class UzuConfig(Config, vendor="uzu"):
    """Choose a Mirai catalogue model and, optionally, its download directory."""

    model: str = "trymirai/Qwen3.5-0.8B-M"
    cache_dir: str | None = None
    download_missing: bool = True
    persist_kv_cache: bool = True
    checkpoint_dir: str | None = None
    context_window: int | None = Field(default=None, gt=0, le=2**32 - 1)
    max_tokens: int = Field(default=1024, gt=0, le=2**32 - 1)

    @field_validator("model", "cache_dir", "checkpoint_dir")
    @classmethod
    def _nonempty(cls, value: str | None) -> str | None:
        if value is not None and not value.strip():
            raise ValueError("expected a non-empty model or directory name")
        return value


class Uzu(
    ModelLibrary,
    Provider[UzuConfig],
    config=UzuConfig,
    metadata=("uzu_sampling", "capability_prompt"),
    room_as="uzu_session_id",
):
    """Generate locally, optionally downloading the selected model on first use."""
