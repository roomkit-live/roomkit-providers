"""Chert iMessage providers backed by the native Rust client."""

from __future__ import annotations

from typing import TYPE_CHECKING, overload

if TYPE_CHECKING:
    from roomkit.providers.imessage import (
        ChertConfig,
        ChertIMessageProvider,
        ChertSharedConfig,
        ChertSharedIMessageProvider,
    )

__all__ = ["chert_provider"]


@overload
def chert_provider(config: ChertConfig) -> ChertIMessageProvider: ...


@overload
def chert_provider(config: ChertSharedConfig) -> ChertSharedIMessageProvider: ...


def chert_provider(
    config: ChertConfig | ChertSharedConfig,
) -> ChertIMessageProvider | ChertSharedIMessageProvider:
    """Use the native client for Chert delivery, inbound events and status queries.

    Requires a RoomKit version with IMessageChannel. Import lazily so other
    providers can still be used on earlier releases.
    """
    try:
        from roomkit.providers.imessage import ChertConfig, ChertSharedConfig
    except ModuleNotFoundError as exc:
        if exc.name != "roomkit.providers.imessage":
            raise
        raise ImportError("Chert requires RoomKit with IMessageChannel (RFC A.19)") from exc

    from ._chert import Dedicated, Shared

    if isinstance(config, ChertConfig):
        return Dedicated(config)
    if isinstance(config, ChertSharedConfig):
        return Shared(config)
    raise TypeError("Expected ChertConfig or ChertSharedConfig")
