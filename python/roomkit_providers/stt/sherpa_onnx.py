"""Local Sherpa-ONNX STT using the installed C runtime."""

from __future__ import annotations

from typing import ClassVar, Literal

from pydantic import Field

from ._config import LocalConfig
from ._provider import LocalStreamingProvider

__all__ = ["SherpaOnnxSTTConfig", "SherpaOnnxSTTProvider"]


class SherpaOnnxSTTConfig(LocalConfig, vendor="sherpa_onnx", extra="forbid"):
    """Use from_local_model or supply paths to a trusted local export."""

    local_model_kind: ClassVar[str] = "sherpa-onnx-stt"
    _runtime_version: ClassVar[str] = "2.0.4"
    _service_name: ClassVar[str] = "SherpaOnnxSTT"
    mode: Literal["transducer", "whisper", "moonshine", "qwen3_asr"] = "transducer"
    tokens: str = ""
    encoder: str = ""
    decoder: str = ""
    joiner: str = ""
    model_type: str = ""
    conv_frontend: str = ""
    tokenizer: str = ""
    language: str = "en"
    stream_language: str = ""
    task: Literal["transcribe", "translate"] = "transcribe"
    sample_rate: int = Field(default=16000, gt=0, le=2**31 - 1)
    num_threads: int = Field(default=2, gt=0, le=2**31 - 1)
    provider: Literal["cpu", "cuda"] = "cpu"
    enable_endpoint_detection: bool = True
    rule1_min_trailing_silence: float = Field(default=2.4, ge=0, allow_inf_nan=False)
    rule2_min_trailing_silence: float = Field(default=1.2, ge=0, allow_inf_nan=False)
    rule3_min_utterance_length: float = Field(default=20.0, ge=0, allow_inf_nan=False)
    tail_padding_s: float = Field(default=0.66, ge=0, allow_inf_nan=False)


class SherpaOnnxSTTProvider(
    LocalStreamingProvider[SherpaOnnxSTTConfig], config=SherpaOnnxSTTConfig
):
    """Stream a transducer or transcribe complete PCM passages locally.

    A transducer with a model_type hint, Whisper, Moonshine and Qwen3-ASR
    use offline recognition. For Qwen3-ASR set language="" for automatic
    detection or pass a language per utterance. Graphs load on first use.
    """
