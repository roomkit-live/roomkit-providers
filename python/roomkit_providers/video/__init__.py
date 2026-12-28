"""Video stages and recorders. Install the video extra for PyAV or local-video for OpenCV."""

from ._decoder import PyAVVideoDecoder
from ._encoder import PyAVVideoEncoder
from ._media import PyAVMediaRecorder
from ._opencv import OpenCVVideoRecorder
from ._recorder import PyAVVideoRecorder
from ._resizer import PyAVVideoResizer

__all__ = [
    "OpenCVVideoRecorder",
    "PyAVMediaRecorder",
    "PyAVVideoDecoder",
    "PyAVVideoEncoder",
    "PyAVVideoRecorder",
    "PyAVVideoResizer",
]
