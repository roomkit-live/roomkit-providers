"""Wake phrase detection on Sherpa-ONNX or TinyASR."""

from .sherpa_onnx import SherpaOnnxWakeWordConfig, SherpaOnnxWakeWordDetector
from .tinyasr import TinyAsrWakeWordConfig, TinyAsrWakeWordDetector

__all__ = [
    "SherpaOnnxWakeWordConfig",
    "SherpaOnnxWakeWordDetector",
    "TinyAsrWakeWordConfig",
    "TinyAsrWakeWordDetector",
]
