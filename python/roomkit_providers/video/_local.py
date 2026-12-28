"""Local video backend using system webcam via OpenCV.

Requires ``opencv-python-headless``::

    pip install roomkit-providers[local-video]
"""

from __future__ import annotations

import asyncio
import logging
import time
from functools import partial
from typing import TYPE_CHECKING, Any

from roomkit.video import VideoCapability, VideoSession

from ._capture import CaptureBackend, _Capture

if TYPE_CHECKING:
    import cv2 as _cv2_type

logger = logging.getLogger("roomkit.video.local")


def _import_cv2() -> Any:
    """Import OpenCV, raising a clear error if missing."""
    try:
        import cv2

        return cv2
    except ImportError as exc:
        raise ImportError(
            "opencv-python-headless is required for LocalVideoBackend. "
            "Install it with: pip install roomkit-providers[local-video]"
        ) from exc


class LocalVideoBackend(CaptureBackend):
    """Local webcam video backend using OpenCV.

    Captures frames from a local camera and fires
    ``on_video_received`` callbacks with raw RGB frames. A failed read
    ends the session and fires ``on_client_disconnected`` once. An explicit
    stop keeps the session available to resume.
    """

    def __init__(
        self,
        *,
        device: int = 0,
        fps: int = 30,
        width: int = 640,
        height: int = 480,
    ) -> None:
        self._cv2 = _import_cv2()
        self._device = device
        self._width = width
        self._height = height

        super().__init__(fps, {"device": device, "width": width, "height": height})

    @property
    def name(self) -> str:
        return "LocalVideoBackend"

    @property
    def capabilities(self) -> VideoCapability:
        return VideoCapability.NONE

    def _start_reader(self, session: VideoSession, capture: _Capture) -> None:
        cap = self._cv2.VideoCapture(self._device)
        try:
            width, height = self._configure(cap)
            self._start_worker(
                session, capture, partial(self._read_frames, session, capture, cap, width, height)
            )
        except Exception:
            cap.release()
            raise

    def _configure(self, cap: _cv2_type.VideoCapture) -> tuple[int, int]:
        if not cap.isOpened():
            raise RuntimeError(
                f"Cannot open camera device {self._device}. "
                "Check that a camera is connected and not in use."
            )

        cap.set(self._cv2.CAP_PROP_FRAME_WIDTH, self._width)
        cap.set(self._cv2.CAP_PROP_FRAME_HEIGHT, self._height)
        cap.set(self._cv2.CAP_PROP_FPS, self._fps)

        # Read actual dimensions (camera may not support requested size)
        actual_w = int(cap.get(self._cv2.CAP_PROP_FRAME_WIDTH))
        actual_h = int(cap.get(self._cv2.CAP_PROP_FRAME_HEIGHT))
        actual_fps = cap.get(self._cv2.CAP_PROP_FPS)
        logger.info(
            "Camera opened: %dx%d @ %.1f fps (requested %dx%d @ %d fps)",
            actual_w,
            actual_h,
            actual_fps,
            self._width,
            self._height,
            self._fps,
        )

        return actual_w, actual_h

    def _read_frames(
        self,
        session: VideoSession,
        capture: _Capture,
        cap: _cv2_type.VideoCapture,
        width: int,
        height: int,
        loop: asyncio.AbstractEventLoop,
    ) -> None:
        stop = capture.stop
        try:
            while not stop.is_set():
                started = time.monotonic()
                ok, bgr_frame = cap.read()
                if stop.is_set():
                    return
                if not ok:
                    logger.warning("Camera read failed for session %s", session.id[:8])
                    return
                rgb = self._cv2.cvtColor(bgr_frame, self._cv2.COLOR_BGR2RGB)
                self._publish(session, capture, loop, rgb.tobytes(), width, height)
                stop.wait(max(0.0, 1.0 / self._fps - (time.monotonic() - started)))
        finally:
            try:
                cap.release()
            except Exception as exc:
                capture.release_error = exc
                logger.exception("Camera release failed for session %s", session.id[:8])
