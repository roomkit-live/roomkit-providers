"""Resumable video generation, independent of the room delivery pipeline."""

from __future__ import annotations

from typing import Any, Literal, Protocol, runtime_checkable

from pydantic import BaseModel, ConfigDict, Field

__all__ = ["VideoGenerationProvider", "VideoJob", "VideoRequest"]


class VideoRequest(BaseModel):
    """Each reference is a single file_id, video_id or media URL field."""

    model_config = ConfigDict(extra="forbid", frozen=True)
    prompt: str = Field(min_length=1, repr=False)
    duration: int | None = Field(default=None, gt=0, strict=True)
    ratio: str | None = None
    reference_images: list[dict[str, str]] = Field(default_factory=list, repr=False)
    reference_videos: list[dict[str, str]] = Field(default_factory=list, repr=False)
    reference_audios: list[dict[str, str]] = Field(default_factory=list, repr=False)
    previous_video: dict[str, str] | None = Field(default=None, repr=False)
    safety_identifier: str | None = Field(default=None, min_length=1, repr=False)


class VideoJob(BaseModel):
    """Save id before waiting. A failed job retains the service's error and retry guidance."""

    model_config = ConfigDict(frozen=True)
    id: str
    status: Literal["queued", "in_progress", "completed", "failed"]
    progress: int | None = None
    seconds: str | None = None
    size: str | None = None
    error: dict[str, Any] | None = Field(default=None, repr=False)


@runtime_checkable
class VideoGenerationProvider(Protocol):
    """Only create submits a new render. Save the id for get and download."""

    async def create(self, request: VideoRequest) -> VideoJob: ...
    async def get(self, id: str) -> VideoJob: ...
    async def download(self, id: str) -> bytes: ...
