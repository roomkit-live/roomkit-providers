"""Video sources, processing stages and recorders with optional device dependencies."""

from ._censor import CensorVideoFilter
from ._decoder import PyAVVideoDecoder
from ._effects import VideoEffectTransform
from ._encoder import PyAVVideoEncoder
from ._image import ImageOverlayRenderer
from ._local import LocalVideoBackend
from ._media import PyAVMediaRecorder
from ._mediapipe_face_touch import FaceTouchConfig, FaceTouchFilter, FaceTouchSensitivity, FaceZone
from ._opencv import OpenCVVideoRecorder
from ._recorder import PyAVVideoRecorder
from ._resizer import PyAVVideoResizer
from ._rich import RichOverlayRenderer
from ._screen import ScreenCaptureBackend
from ._subtitle import subtitle_overlay
from ._text import TextOverlayRenderer
from ._watermark import WatermarkFilter
from ._yolo import YOLODetectorFilter

__all__ = [
    "CensorVideoFilter",
    "FaceTouchConfig",
    "FaceTouchFilter",
    "FaceTouchSensitivity",
    "FaceZone",
    "ImageOverlayRenderer",
    "LocalVideoBackend",
    "OpenCVVideoRecorder",
    "PyAVMediaRecorder",
    "PyAVVideoDecoder",
    "PyAVVideoEncoder",
    "PyAVVideoRecorder",
    "PyAVVideoResizer",
    "RichOverlayRenderer",
    "ScreenCaptureBackend",
    "TextOverlayRenderer",
    "VideoEffectTransform",
    "WatermarkFilter",
    "YOLODetectorFilter",
    "subtitle_overlay",
]
