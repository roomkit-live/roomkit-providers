"""On-device chat with the embedded Uzu engine."""

from pydantic import Field, field_validator
from roomkit.providers.ai import AIContext

from ._config import Config
from ._provider import Provider

__all__ = ["Uzu", "UzuConfig"]


class UzuConfig(Config, vendor="uzu"):
    """Choose a Mirai catalogue model and, optionally, its download directory."""

    model: str = "trymirai/Qwen3.5-0.8B-M"
    cache_dir: str | None = None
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
    Provider[UzuConfig],
    config=UzuConfig,
    metadata=("uzu_sampling", "uzu_session_id", "capability_prompt"),
):
    """Download the selected model on first use and generate locally."""

    def _request(self, context: AIContext) -> str:
        if context.room is not None:
            # Uzu only needs the room identity to reuse its local KV session.
            metadata = {**context.metadata, "uzu_session_id": context.room.room.id}
            context = context.model_copy(update={"metadata": metadata})
        return super()._request(context)
