"""Screen capture video backend using mss.

Captures the screen (or a region) and delivers raw RGB frames
via the standard ``on_video_received`` callback.

Requires ``mss``::

    pip install roomkit-providers[screen-capture]
"""

from __future__ import annotations

import asyncio
import logging
import threading
import time
from functools import partial
from math import ceil
from typing import Any

from roomkit.video import VideoCapability, VideoSession

from ._capture import CaptureBackend, _Capture

logger = logging.getLogger("roomkit.video.screen")


def _import_mss() -> Any:
    """Import mss, raising a clear error if missing."""
    try:
        import mss

        return mss
    except ImportError as exc:
        raise ImportError(
            "mss is required for ScreenCaptureBackend. "
            "Install it with: pip install roomkit-providers[screen-capture]"
        ) from exc


class ScreenCaptureBackend(CaptureBackend):
    """Screen capture backend using mss.

    Captures frames from the screen (full monitor or a region) and fires
    ``on_video_received`` callbacks with raw RGB frames.
    """

    def __init__(
        self,
        *,
        monitor: int = 1,
        region: tuple[int, int, int, int] | None = None,
        fps: int = 5,
        scale: float = 1.0,
        diff_threshold: float = 0.0,
    ) -> None:
        if fps < 1:
            raise ValueError(f"fps must be >= 1, got {fps}")
        if not 0.0 < scale <= 1.0:
            raise ValueError(f"scale must be in (0.0, 1.0], got {scale}")

        self._mss = _import_mss()
        self._monitor = monitor
        self._region = region
        self._scale = scale
        self._diff_threshold = diff_threshold

        super().__init__(fps, {"monitor": monitor, "scale": scale})

    @property
    def name(self) -> str:
        return "ScreenCaptureBackend"

    @property
    def capabilities(self) -> VideoCapability:
        return VideoCapability.SCREEN_SHARE

    async def disconnect(self, session: VideoSession) -> None:
        if await self._end(session):
            await self._notify_disconnect(session)

    def _start_reader(self, session: VideoSession, capture: _Capture) -> None:
        self._start_worker(session, capture, partial(self._read_frames, session, capture))

    def _read_frames(
        self, session: VideoSession, capture: _Capture, loop: asyncio.AbstractEventLoop
    ) -> None:
        frame_interval = 1.0 / self._fps
        prev_sample: bytes | None = None
        stop_event = capture.stop
        # MSS owns thread-local display resources, including during close.
        factory = getattr(self._mss, "MSS", None) or self._mss.mss
        with factory() as sct:
            monitor = self._resolve_monitor(sct)
            while not stop_event.is_set():
                frame_start = time.monotonic()

                screenshot = sct.grab(monitor)
                rgb_bytes = screenshot.rgb
                # Always use actual screenshot dimensions (differs from monitor
                # dict on HiDPI/Retina displays where pixels != logical size).
                width = screenshot.width
                height = screenshot.height

                # Optional scaling
                if self._scale < 1.0:
                    rgb_bytes, width, height = self._downscale(rgb_bytes, width, height)

                # Optional diff-based frame skipping
                skip, sample = self._check_diff(rgb_bytes, prev_sample)
                if skip:
                    self._throttle(frame_start, frame_interval, stop_event)
                    continue
                prev_sample = sample

                self._publish(session, capture, loop, rgb_bytes, width, height)
                self._throttle(frame_start, frame_interval, stop_event)

    def _resolve_monitor(self, sct: Any) -> dict[str, int]:
        """Resolve the monitor dict from config."""
        if self._region is not None:
            left, top, w, h = self._region
            return {"left": left, "top": top, "width": w, "height": h}

        if not 0 <= self._monitor < len(sct.monitors):
            raise RuntimeError(
                f"Monitor {self._monitor} not found. "
                f"Available: {len(sct.monitors) - 1} monitors "
                f"(use 0 for all, 1..N for individual)"
            )
        monitor: dict[str, int] = sct.monitors[self._monitor]
        return monitor

    def _downscale(self, rgb_bytes: bytes, width: int, height: int) -> tuple[bytes, int, int]:
        """Sample on the requested grid, including fractional strides."""
        import numpy as np

        image = np.frombuffer(rgb_bytes, dtype=np.uint8).reshape(height, width, 3)
        cols = max(1, ceil(width * self._scale))
        rows = max(1, ceil(height * self._scale))
        x = np.arange(cols) * width // cols
        y = np.arange(rows) * height // rows
        return image[y[:, None], x].tobytes(), cols, rows

    _SAMPLE_STRIDE = 300  # One RGB triplet per hundred pixels.

    def _check_diff(self, rgb_bytes: bytes, prev_sample: bytes | None) -> tuple[bool, bytes]:
        """Check if frame differs enough from previous and return the sample.

        Returns:
            (should_skip, current_sample) — skip=True means too similar.
        """
        if self._diff_threshold <= 0:
            return False, b""
        sample = b"".join(rgb_bytes[channel :: self._SAMPLE_STRIDE] for channel in range(3))
        if prev_sample is None:
            return False, sample

        if len(sample) != len(prev_sample):
            return False, sample

        total_diff = sum(abs(a - b) for a, b in zip(sample, prev_sample, strict=False))
        max_diff = len(sample) * 255
        pct = total_diff / max_diff if max_diff > 0 else 0.0
        return pct < self._diff_threshold, sample

    @staticmethod
    def _throttle(frame_start: float, frame_interval: float, stop_event: threading.Event) -> None:
        elapsed = time.monotonic() - frame_start
        sleep_time = frame_interval - elapsed
        if sleep_time > 0:
            stop_event.wait(timeout=sleep_time)
