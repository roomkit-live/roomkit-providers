"""Video sources, codec stages and recorders with optional device dependencies."""

from ._decoder import PyAVVideoDecoder
from ._encoder import PyAVVideoEncoder
from ._local import LocalVideoBackend
from ._media import PyAVMediaRecorder
from ._opencv import OpenCVVideoRecorder
from ._recorder import PyAVVideoRecorder
from ._resizer import PyAVVideoResizer
from ._screen import ScreenCaptureBackend

__all__ = [
    "LocalVideoBackend",
    "OpenCVVideoRecorder",
    "PyAVMediaRecorder",
    "PyAVVideoDecoder",
    "PyAVVideoEncoder",
    "PyAVVideoRecorder",
    "PyAVVideoResizer",
    "ScreenCaptureBackend",
]
