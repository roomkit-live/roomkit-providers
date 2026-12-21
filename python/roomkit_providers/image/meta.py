"""Meta's Muse Image, on its images API: a generation, or an edit of reference
images, each request answered by every image it asks.

    from roomkit_providers.image.meta import MetaImage, MetaImageConfig

    provider = MetaImage(MetaImageConfig(api_key=...))

``MetaImage`` is a RoomKit ``ImageProvider``: it takes the place of RoomKit's
own ``MetaImageProvider``.
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Literal

from pydantic import Field, SecretStr, field_validator

from ._config import Config
from ._provider import HttpImageProvider

__all__ = ["MetaImage", "MetaImageConfig"]


class MetaImageConfig(Config, vendor="meta", stands_for="roomkit.providers.meta.MetaImageConfig"):
    """What a Meta image provider is configured with: RoomKit's
    ``MetaImageConfig``.

    Attributes:
        api_key: The key, sent as a bearer token. One that is not ASCII,
            which no header can carry, is refused, as RoomKit's
            configuration refuses it.
        base_url: Meta's endpoint, ``https://api.meta.ai/v1`` when left out.
        model: The model that draws, ``muse-image-1.0`` when left out.
        tools: The tools the generator may use while it draws
            (``web_search``, ``image_search``, ``shell``): none when left
            out, where Meta turns all three on for a request that says
            nothing.
        reasoning_strength: How many refinement passes every request asks.
        moderation: The moderation every request asks.
        output_format: The encoding every request asks.
        safety_identifier: Pseudonymous identifier of the end user.
        timeout: The time, in seconds, an answer may take.
        connect_timeout: The time, in seconds, a connection may take.

    ``repr`` never shows the key.
    """

    api_key: SecretStr
    base_url: str = "https://api.meta.ai/v1"
    model: str = "muse-image-1.0"
    tools: list[Literal["web_search", "image_search", "shell"]] = []
    reasoning_strength: Literal["low", "high"] | None = None
    moderation: Literal["auto", "low"] | None = None
    output_format: Literal["png", "jpeg", "webp"] | None = None
    safety_identifier: str | None = Field(default=None, min_length=1, max_length=64, repr=False)
    timeout: float = 120.0
    connect_timeout: float = 5.0

    @field_validator("api_key")
    @classmethod
    def _header_safe(cls, value: SecretStr) -> SecretStr:
        # The words are RoomKit's, and never the key's.
        if not value.get_secret_value().isascii():
            raise ValueError(
                "api_key holds a non-ASCII character (a placeholder such as '…' "
                "copied as is?): an HTTP Authorization header cannot carry it"
            )
        return value


if TYPE_CHECKING:
    from roomkit.providers.meta import MetaImageConfig as RoomKitMetaImageConfig

    _Accepted = MetaImageConfig | RoomKitMetaImageConfig
else:
    _Accepted = MetaImageConfig


class MetaImage(HttpImageProvider[_Accepted], config=MetaImageConfig):
    """Generate or edit images in one billable request.

    With ``muse-image-2.0``, use exact dimensions, up to ten references and
    ``output_format``. Pass a reference URL of ``meta-file://file-abc123``
    to reuse a Files API upload. Image 1.0 keeps its ratio-based sizes,
    reasoning, search tools and moderation settings.
    """
