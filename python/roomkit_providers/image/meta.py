"""Meta's Muse Image, on its images API: a generation, or an edit of reference
images, each request answered by every image it asks.

    from roomkit_providers.image.meta import MetaImage, MetaImageConfig

    provider = MetaImage(MetaImageConfig(api_key=...))

``MetaImage`` is a RoomKit ``ImageProvider``: it takes the place of RoomKit's
own ``MetaImageProvider``.
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Literal

from pydantic import SecretStr, field_validator

from ._config import Config
from ._provider import Provider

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


class MetaImage(Provider[_Accepted], config=MetaImageConfig):
    """Meta's Muse Image, as a RoomKit image provider: one request draws the
    ``n`` images asked; the tools the generator may use are off unless the
    configuration or a call's ``search_types`` asks them; a size sets the
    ratio, ``auto`` included; reference images make an edit. The controls
    of ``generate_with_options`` are the catalogue's: ``output_format``,
    ``moderation``, ``thinking_level`` (``minimal`` asks ``low``) and
    ``search_types``. A mask and a progress callback are refused.

    ``config`` is this module's ``MetaImageConfig``, or RoomKit's own, for a
    host that moves from RoomKit's ``MetaImageProvider``. It is read once,
    when the provider is built. A paid generation is never tried again on
    its own.
    """
