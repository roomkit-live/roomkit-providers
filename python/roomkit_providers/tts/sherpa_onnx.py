"""Offline Sherpa-ONNX synthesis with the installed CPU or CUDA runtime."""

from typing import ClassVar, Literal, Self

from pydantic import Field, model_validator

from ._config import LocalConfig
from ._provider import Provider

__all__ = ["SherpaOnnxTTSConfig", "SherpaOnnxTTSProvider"]


class SherpaOnnxTTSConfig(LocalConfig, vendor="sherpa_onnx", extra="forbid"):
    """Use a local registry entry or supply the path to each model asset."""

    _runtime: ClassVar[tuple[str, str]] = ("sherpa_onnx", "2.0.4")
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


class SherpaOnnxTTSProvider(Provider[SherpaOnnxTTSConfig], config=SherpaOnnxTTSConfig):
    """Use the installed Sherpa engine for VITS, Kokoro or Kitten."""
