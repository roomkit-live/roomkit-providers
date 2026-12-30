"""Configuration shared by speech synthesizers."""

from pathlib import Path
from typing import Any, Self

from roomkit_providers.local_models import FromLocalModel

from ..llm._config import Config

__all__ = ["Config", "LocalConfig"]


class LocalConfig(Config, FromLocalModel, kind=Config._kind):
    """Resolve models with an indexed table of named speakers."""

    @classmethod
    def from_local_model(
        cls,
        name: str,
        *,
        voice: str | None = None,
        models_dir: str | Path | None = None,
        **overrides: Any,
    ) -> Self:
        """Resolve an installed model and select a voice by name or index."""
        cfg = super().from_local_model(name, models_dir=models_dir, **overrides)
        if voice is None:
            return cfg
        return cls(**{**cfg.model_dump(), "speaker_id": cfg.speaker_id_for(voice)})

    def speaker_id_for(self, voice: str | None) -> int:
        """Map a voice to the index in the exported speaker table."""
        if voice is None:
            return self.speaker_id
        if voice in self.voice_names:
            return self.voice_names.index(voice)
        if voice.isascii() and voice.isdecimal() and int(voice) <= 2**31 - 1:
            return int(voice)
        named = ", ".join(self.voice_names) or "none (this config names no voices)"
        raise ValueError(f"Unknown voice {voice!r}; named voices: {named}")
