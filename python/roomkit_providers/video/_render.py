"""Pixel operations shared by the text, image and table renderers."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from roomkit.video.pipeline.overlay import OverlayPosition

if TYPE_CHECKING:
    import numpy as np


def import_numpy() -> Any:
    import numpy

    return numpy


def import_cv2() -> Any:
    """Import OpenCV, raising a helpful error if missing."""
    try:
        import cv2

        return cv2
    except ImportError as exc:
        raise ImportError(
            "opencv is required for overlay rendering. "
            "Install with: pip install roomkit-providers[local-video]"
        ) from exc


def compute_position(
    position: OverlayPosition,
    frame_w: int,
    frame_h: int,
    content_w: int,
    content_h: int,
    custom_x: int = 0,
    custom_y: int = 0,
    padding: int = 10,
) -> tuple[int, int]:
    """Compute top-left (x, y) for an overlay given its position."""
    if position == OverlayPosition.CUSTOM:
        return custom_x, custom_y

    # Format: "vertical-horizontal" e.g. "top-left", "bottom-center"
    # Special case: "center" (no dash) means both axes centered
    h_align = position.value.split("-")[-1] if "-" in position.value else "center"
    v_align = position.value.split("-")[0] if "-" in position.value else "center"

    if h_align == "left":
        x = padding
    elif h_align == "right":
        x = frame_w - content_w - padding
    else:
        x = (frame_w - content_w) // 2

    if v_align == "top":
        y = padding
    elif v_align == "bottom":
        y = frame_h - content_h - padding
    else:
        y = (frame_h - content_h) // 2

    return max(0, x), max(0, y)


# -- Shared blitting ------------------------------------------------------


def blit_rgba(
    canvas: np.ndarray,
    patch: np.ndarray,
    x: int,
    y: int,
    opacity: float,
    np_mod: Any,
) -> np.ndarray:
    """Blit an RGBA patch onto an RGB canvas with alpha blending.

    Args:
        canvas: Target RGB array (H, W, 3) uint8.
        patch: Source RGBA array (H, W, 4) uint8.
        x: Top-left x on the canvas.
        y: Top-left y on the canvas.
        opacity: Global opacity multiplier (0.0–1.0).
        np_mod: The numpy module reference.
    """
    ch, cw = canvas.shape[:2]
    ph, pw = patch.shape[:2]

    x1, y1 = max(0, x), max(0, y)
    x2 = min(cw, x + pw)
    y2 = min(ch, y + ph)
    if x1 >= x2 or y1 >= y2:
        return canvas

    px1, py1 = x1 - x, y1 - y
    region = patch[py1 : py1 + (y2 - y1), px1 : px1 + (x2 - x1)]
    alpha = region[:, :, 3:4].astype(np_mod.float32) / 255.0 * opacity
    rgb = region[:, :, :3].astype(np_mod.float32)

    bg = canvas[y1:y2, x1:x2].astype(np_mod.float32)
    canvas[y1:y2, x1:x2] = ((1.0 - alpha) * bg + alpha * rgb).astype(np_mod.uint8)
    return canvas
