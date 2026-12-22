"""Native services for RoomKit's distributed turn backend."""

from __future__ import annotations

import asyncio
from typing import Any

from roomkit.turns import DistributedTurnBackend, TurnTimeouts

from roomkit_providers import _native
from roomkit_providers._redis import owned_client

from ._ports import Ports

__all__ = ["RedisTurnBackend"]


class RedisTurnBackend(DistributedTurnBackend):
    """Run turns across processes using Redis streams and the shared turn registry.

    Use the same URL, prefix and timeouts on the room owner and its executors.
    This backend owns the connections it opens. Close it with the kit.
    """

    def __init__(
        self,
        url: str | None = None,
        *,
        client: Any = None,
        key_prefix: str = "roomkit:turns",
        timeouts: TurnTimeouts | None = None,
        _loop_back: bool = False,
    ) -> None:
        if client is not None and url is None:
            raise ValueError("Use roomkit.RedisTurnBackend with url= and client= to share a client")
        owned_client(client, "roomkit.RedisTurnBackend")
        timeouts = timeouts or TurnTimeouts()
        self._ports = Ports(_native._RedisTurns(url, key_prefix, timeouts.heartbeat_timeout))
        super().__init__(self._ports, self._ports, timeouts=timeouts, _loop_back=_loop_back)

    async def _shut(self, until: float | None) -> set[asyncio.Task[Any]]:
        if self._closed:
            return set()
        try:
            return await super()._shut(until)
        finally:
            self._ports.close()
