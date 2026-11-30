"""A Telegram provider's configuration: the one every provider shares, the
configuration of ``roomkit_providers.llm``, read by the Telegram entries of
the native module: a vendor of another kind may hold a Telegram vendor's
name."""

from __future__ import annotations

from ..llm._config import Config as _Shared
from ..llm._config import Veiled

__all__ = ["Config", "Veiled"]


class Config(_Shared, kind="telegram"):
    """What every Telegram provider's configuration does: the shared one's
    rules, its vendor's own reading taken from the Telegram entries. Every
    secret it states crosses to the native module apart from its JSON form:
    its key, and any other ``SecretStr`` member."""

    @property
    def base_url(self) -> str:
        """Where the platform's methods are answered: the server, ``/bot``
        and the token. It holds the token and must never reach a log."""
        token = self.bot_token.get_secret_value()  # type: ignore[attr-defined]
        return f"{self.api_base_url}/bot{token}"  # type: ignore[attr-defined]

    @property
    def file_base_url(self) -> str:
        """Where a resolved file is downloaded from: the server, ``/file/bot``
        and the token. It holds the token and must never reach a log."""
        token = self.bot_token.get_secret_value()  # type: ignore[attr-defined]
        return f"{self.api_base_url}/file/bot{token}"  # type: ignore[attr-defined]
