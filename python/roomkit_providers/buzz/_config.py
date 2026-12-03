"""A Buzz provider's configuration: the one every provider shares, the
configuration of ``roomkit_providers.llm``, read by the Buzz entries of the
native module: a vendor of another kind may hold a Buzz vendor's name."""

from __future__ import annotations

import os
from collections.abc import Iterator
from typing import Any, Self

from roomkit.providers.utils import without_user_information

from ..llm._config import Config as _Shared
from ..llm._config import Veiled

__all__ = ["Config", "Veiled"]


class Config(_Shared, kind="buzz"):
    """What every Buzz provider's configuration does: the shared one's
    rules, its vendor's own reading taken from the Buzz entries. Every
    secret it states crosses to the native module apart from its JSON form:
    its key, and any other ``SecretStr`` member. Its ``repr`` shows the
    relay's URL as RoomKit's Buzz configuration shows it: without its user
    information, which the source sends as Basic auth, its path kept."""

    def __repr_args__(self) -> Iterator[tuple[str | None, Any]]:
        for name, value in super().__repr_args__():
            if name == "relay_url" and isinstance(value, str):
                value = without_user_information(value)
            yield name, value

    @classmethod
    def from_env(cls, **overrides: Any) -> Self:
        """Build a configuration from Buzz's identity environment variables,
        as RoomKit's ``BuzzConfig.from_env`` builds one.

        Reads ``BUZZ_PRIVATE_KEY`` (or ``NOSTR_PRIVATE_KEY``),
        ``BUZZ_RELAY_URL`` and, where it is set and not empty,
        ``BUZZ_AUTH_TAG``: what every Buzz launcher hands its agents. A key
        or a relay URL that is not set, or set empty, raises ``ValueError``
        in RoomKit's words: no agent is built without an identity.
        ``overrides`` are passed to the model (``owner_pubkey=...``,
        ``leave_on_stop=True``).
        """
        private_key = os.environ.get("BUZZ_PRIVATE_KEY") or os.environ.get("NOSTR_PRIVATE_KEY")
        if not private_key:
            raise ValueError(
                "BUZZ_PRIVATE_KEY (or NOSTR_PRIVATE_KEY) is not set — "
                "refusing to build an identityless agent"
            )
        relay_url = os.environ.get("BUZZ_RELAY_URL")
        if not relay_url:
            raise ValueError("BUZZ_RELAY_URL is not set")
        auth_tag = os.environ.get("BUZZ_AUTH_TAG") or None
        return cls(relay_url=relay_url, private_key=private_key, auth_tag=auth_tag, **overrides)
