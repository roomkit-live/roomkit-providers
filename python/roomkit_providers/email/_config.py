"""An email provider's configuration: the one every provider shares, the
configuration of ``roomkit_providers.llm``, read by the email entries of the
native module: a vendor of another kind may hold an email vendor's name."""

from __future__ import annotations

from ..llm._config import Config as _Shared
from ..llm._config import Veiled

__all__ = ["Config", "Veiled"]


class Config(_Shared, kind="email"):
    """What every email provider's configuration does: the shared one's
    rules, its vendor's own reading taken from the email entries."""
