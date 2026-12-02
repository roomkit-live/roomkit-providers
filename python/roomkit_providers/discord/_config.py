"""A Discord provider's configuration: the one every provider shares, the
configuration of ``roomkit_providers.llm``, read by the Discord entries of
the native module: a vendor of another kind may hold a Discord vendor's
name."""

from __future__ import annotations

from ..llm._config import Config as _Shared
from ..llm._config import Veiled

__all__ = ["Config", "Veiled"]


class Config(_Shared, kind="discord"):
    """What every Discord provider's configuration does: the shared one's
    rules, its vendor's own reading taken from the Discord entries. Every
    secret it states crosses to the native module apart from its JSON form:
    its key, and any other ``SecretStr`` member."""
