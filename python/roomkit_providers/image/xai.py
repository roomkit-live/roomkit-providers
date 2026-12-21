"""xAI's Grok Imagine models, on its images API: a generation, or an edit of
reference images, each request answered by every image it asks.

    from roomkit_providers.image.xai import XAIImage, XAIImageConfig

    provider = XAIImage(XAIImageConfig(api_key=...))

``XAIImage`` is a RoomKit ``ImageProvider``: it takes the place of RoomKit's
own ``XAIImageProvider``.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import HttpImageProvider

__all__ = ["XAIImage", "XAIImageConfig"]


class XAIImageConfig(Config, vendor="xai", stands_for="roomkit.providers.xai.XAIImageConfig"):
    """What an xAI image provider is configured with: RoomKit's
    ``XAIImageConfig``.

    Attributes:
        api_key: The key, sent as a bearer token.
        base_url: xAI's endpoint, ``https://api.x.ai/v1`` when left out.
        model: The model that draws, ``grok-imagine-image-2.0`` when left
            out.
        quality: The rendering effort every request asks.
        resolution: The resolution tier a request asks when it names no
            size (``1k``, ``2k``).
        timeout: The time, in seconds, an answer may take.
        connect_timeout: The time, in seconds, a connection may take.

    ``repr`` never shows the key.
    """

    api_key: SecretStr
    base_url: str = "https://api.x.ai/v1"
    model: str = "grok-imagine-image-2.0"
    quality: str | None = None
    resolution: str | None = None
    timeout: float = 120.0
    connect_timeout: float = 5.0


if TYPE_CHECKING:
    from roomkit.providers.xai import XAIImageConfig as RoomKitXAIImageConfig

    _Accepted = XAIImageConfig | RoomKitXAIImageConfig
else:
    _Accepted = XAIImageConfig


class XAIImage(HttpImageProvider[_Accepted], config=XAIImageConfig):
    """xAI's Grok Imagine models, as a RoomKit image provider: one request
    draws the ``n`` images asked; a size is sent as an aspect ratio and a
    resolution tier, refused when xAI offers neither; reference images make
    an edit, refused for a model the catalogue says does not edit.

    ``config`` is this module's ``XAIImageConfig``, or RoomKit's own, for a
    host that moves from RoomKit's ``XAIImageProvider``. It is read once,
    when the provider is built. A paid generation is never tried again on
    its own.
    """
