"""Local Sherpa-ONNX STT using the installed C runtime."""

from __future__ import annotations

import sys
from importlib.metadata import PackageNotFoundError, distribution
from pathlib import Path
from time import perf_counter
from typing import ClassVar, Literal

from pydantic import Field
from roomkit.local_models import SHERPA_ONNX_STT, FromLocalModel
from roomkit.models import AudioContent
from roomkit.voice import AudioChunk, AudioFrame, TranscriptionResult

from ._config import Config
from ._provider import StreamingProvider

__all__ = ["SherpaOnnxSTTConfig", "SherpaOnnxSTTProvider"]


class SherpaOnnxSTTConfig(Config, FromLocalModel, vendor="sherpa_onnx", extra="forbid"):
    """Use from_local_model or supply paths to a trusted local export."""

    local_model_kind: ClassVar[str] = SHERPA_ONNX_STT
    _service_name: ClassVar[str] = "SherpaOnnxSTT"
    mode: Literal["transducer", "whisper", "moonshine"] = "transducer"
    tokens: str = ""
    encoder: str = ""
    decoder: str = ""
    joiner: str = ""
    model_type: str = ""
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


def _library(provider: str) -> str:
    # The model config never selects executable code. Only load the installed
    # runtime's own library, even if the working directory contains a namesake.
    filename = {
        "win32": "sherpa-onnx-c-api.dll",
        "darwin": "libsherpa-onnx-c-api.dylib",
    }.get(sys.platform, "libsherpa-onnx-c-api.so")
    # The upstream CUDA wheel bundles its own runtime, while CPU wheels
    # put the same C API in the separate core distribution.
    try:
        package = distribution("sherpa-onnx")
    except PackageNotFoundError:
        package = None
    if package is None or "+cuda" not in package.version:
        if provider == "cuda":
            raise ImportError("Install a sherpa-onnx 2.0.3 CUDA wheel for provider='cuda'")
        try:
            package = distribution("sherpa-onnx-core")
        except PackageNotFoundError:
            raise ImportError(
                "Install roomkit-providers[sherpa-onnx] to use Sherpa-ONNX STT"
            ) from None
    if package.version.partition("+")[0] != "2.0.3":
        raise ImportError("Sherpa-ONNX STT requires the 2.0.3 runtime")
    path = Path(package.locate_file(f"sherpa_onnx/lib/{filename}"))
    if not path.is_file():
        raise ImportError(f"sherpa-onnx-core is missing {filename}")
    return str(path.resolve())


class SherpaOnnxSTTProvider(StreamingProvider[SherpaOnnxSTTConfig], config=SherpaOnnxSTTConfig):
    """Stream a transducer or transcribe complete PCM passages locally.

    A transducer with a model_type hint, Whisper and Moonshine use offline
    recognition. The runtime loads the graphs on warmup or first use.
    """

    def __init__(self, config: SherpaOnnxSTTConfig) -> None:
        if not isinstance(config, SherpaOnnxSTTConfig):
            raise TypeError("expected SherpaOnnxSTTConfig")
        self._mode = config.mode
        self._configure_stream(config, _library(config.provider))

    async def transcribe(
        self, audio: AudioContent | AudioChunk | AudioFrame, *, language: str | None = None
    ) -> TranscriptionResult:
        """Record inference time separately from the initial model load."""
        if isinstance(audio, AudioContent):
            raise ValueError("Sherpa-ONNX STT expects decoded PCM16 audio")
        telemetry = getattr(self, "_telemetry", None)
        if telemetry is None:
            return await super().transcribe(audio, language=language)
        await self.warmup()
        start = perf_counter()
        result = await super().transcribe(audio, language=language)
        telemetry.record_metric(
            "roomkit.stt.inference_ms",
            (perf_counter() - start) * 1000,
            unit="ms",
            attributes={"provider": "sherpa_onnx", "mode": self._mode},
        )
        return result
