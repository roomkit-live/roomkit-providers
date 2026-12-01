"""A Teams provider's configuration: the one every provider shares, the
configuration of ``roomkit_providers.llm``, read by the Teams entries of the
native module."""

from __future__ import annotations

from pydantic import model_validator

from .. import _process
from ..llm._config import Config as _Shared
from ..llm._config import Veiled

__all__ = ["Config", "Veiled"]


class Config(_Shared, kind="teams"):
    """What every Teams provider's configuration does: the shared one's
    rules, its vendor's own reading taken from the Teams entries, which
    refuses what RoomKit's configuration of the vendor refuses, in its
    words. Every secret it states crosses to the native module apart from
    its JSON form, by member."""

    @model_validator(mode="after")
    def _read_by_the_vendor(self) -> Config:
        """The vendor's rules of its members, as the native module reads
        them: a refusal raises their ``ValueError``."""
        _process.enter()
        type(self)._form(self.model_dump_json())
        return self

    @property
    def uses_certificate_auth(self) -> bool:
        """Whether the provider authenticates with a certificate: its
        thumbprint is given."""
        return getattr(self, "certificate_thumbprint", None) is not None
