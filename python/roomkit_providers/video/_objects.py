"""Translate model boxes to the public RoomKit detection contract."""

from __future__ import annotations

import math
from dataclasses import dataclass, field
from typing import Any

from roomkit.video import VideoDetectionEvent
from roomkit.video.pipeline.filter import FilterContext, FilterEvent


def _clip(box: Any, width: int, height: int) -> tuple[int, int, int, int] | None:
    try:
        left, top, right, bottom = map(float, box)
    except (ValueError, TypeError, OverflowError):
        return None
    if not all(map(math.isfinite, (left, top, right, bottom))):
        return None
    if left > right or top > bottom:
        return None
    return (
        min(width, max(0, int(left))),
        min(height, max(0, int(top))),
        min(width, max(0, int(right))),
        min(height, max(0, int(bottom))),
    )


@dataclass
class Observation:
    """A malformed box still counts when a downstream filter blocks its label."""

    items: list[dict[str, Any]] = field(default_factory=list)
    placed: list[dict[str, Any]] = field(default_factory=list)

    @classmethod
    def from_model(cls, hits: list[dict[str, Any]], width: int, height: int) -> Observation:
        found = cls()
        for item in hits:
            box = _clip(item["box"], width, height)
            hit = {**item, "box": box}
            found.items.append(hit)
            if box is not None:
                found.placed.append(hit)
        return found

    def publish(
        self, context: FilterContext, sequence: int, previous: set[str], *, cached: bool = False
    ) -> None:
        # A replay has the same labels as the last observation. Merge it with
        # other detectors without emitting new appearances or advancing state.
        report = getattr(context, "report_objects", None)
        if report is not None:
            report(sequence, self.items, previous)
            return
        self._publish_legacy(context, sequence, previous, cached)

    def _publish_legacy(
        self, context: FilterContext, sequence: int, previous: set[str], cached: bool
    ) -> None:
        """SDKs before report_objects expose only the last detector's fields."""
        best: dict[str, dict[str, Any]] = {}
        for item in self.placed:
            label, confidence = item["label"], item["confidence"]
            if not label.strip() or not 0 <= confidence <= 1:
                raise ValueError("Invalid category or confidence")
            if label not in best or confidence > best[label]["confidence"]:
                best[label] = item
        context.labels_detected = {item["label"] for item in self.items}
        context.metadata["detections"] = self.placed.copy()
        if cached:
            return
        for label in sorted(best.keys() - previous):
            item = best[label]
            event = VideoDetectionEvent(
                kind="object",
                labels=[label],
                confidence=item["confidence"],
                metadata={"box": list(item["box"])},
                frame_sequence=sequence,
            )
            context.events.append(FilterEvent(kind="object", data=event))
