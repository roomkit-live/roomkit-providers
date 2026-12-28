"""Default subtitle renderer for RoomKit's transcription hooks."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from roomkit.video.pipeline.overlay import OverlayFilter, OverlayPosition, SubtitleManager

from ._text import TextOverlayRenderer

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

    from roomkit import RoomKit


def subtitle_overlay(
    kit: RoomKit,
    *,
    overlay_filter: OverlayFilter | None = None,
    translate_fn: Callable[[str], Awaitable[str]] | None = None,
    position: OverlayPosition = OverlayPosition.BOTTOM_CENTER,
    max_lines: int = 2,
    room_id: str | None = None,
    **style: Any,
) -> OverlayFilter:
    """One-liner: create an overlay filter with live subtitles.

    Returns the :class:`OverlayFilter` to add to
    ``VideoPipelineConfig.filters``.

    Example::

        overlay = subtitle_overlay(kit, font_scale=0.8)
        config = VideoPipelineConfig(filters=[overlay])
    """
    if overlay_filter is None:
        overlay_filter = OverlayFilter(renderers=[TextOverlayRenderer()])
    # Keep unscoped subtitles usable on releases before room filtering.
    options = {} if room_id is None else {"room_id": room_id}
    manager = SubtitleManager(
        kit,
        overlay_filter=overlay_filter,
        position=position,
        translate_fn=translate_fn,
        max_lines=max_lines,
        style=style or None,
        **options,
    )
    return manager.overlay_filter
