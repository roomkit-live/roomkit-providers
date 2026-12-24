"""Offline Sherpa-ONNX synthesis with the installed CPU or CUDA runtime."""

from pathlib import Path
from typing import Any, ClassVar, Literal, Self

from pydantic import Field, model_validator
from roomkit.local_models import FromLocalModel

from .._speech_runtime import library
from ._config import Config
from ._provider import Provider

__all__ = ["SherpaOnnxTTSConfig", "SherpaOnnxTTSProvider"]


class SherpaOnnxTTSConfig(Config, FromLocalModel, vendor="sherpa_onnx", extra="forbid"):
    """Use a local registry entry or supply the path to each model asset."""

    local_model_kind: ClassVar[str] = "sherpa-onnx-tts"
    model: str = ""
    tokens: str = ""
    data_dir: str = ""
    lexicon: str = ""
    speaker_id: int = Field(default=0, ge=0, le=2**31 - 1)
    speed: float = Field(default=1.0, gt=0, allow_inf_nan=False)
    sample_rate: int = Field(default=22050, gt=0, le=2**31 - 1)
    num_threads: int = Field(default=2, gt=0, le=2**31 - 1)
    provider: str = Field(default="cpu", min_length=1)
    model_type: Literal["vits", "kokoro", "kitten"] = "vits"
    voices: str = ""
    lang: str = ""
    voice_names: tuple[str, ...] = ()

    @model_validator(mode="after")
    def _check_assets(self) -> Self:
        if self.model_type in ("kokoro", "kitten") and not self.voices:
            raise ValueError(f"A {self.model_type} model needs its voices.bin")
        return self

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


class SherpaOnnxTTSProvider(Provider[SherpaOnnxTTSConfig], config=SherpaOnnxTTSConfig):
    """Use the installed Sherpa engine for VITS, Kokoro or Kitten."""

    @staticmethod
    def _runtime(options: Config) -> str:
        return library("sherpa_onnx", "2.0.4", options.provider)
