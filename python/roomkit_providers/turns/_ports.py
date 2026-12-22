"""Adapt the SDK's turn messages and leases to the Redis broker and registry."""

from __future__ import annotations

from collections.abc import Sequence

from roomkit.turns import (
    Beat,
    Beats,
    BeatWriter,
    BrokerMessage,
    InboxEntry,
    RegistryView,
    TurnBroker,
    TurnInbox,
    TurnRegistry,
)

from roomkit_providers import _native
from roomkit_providers._redis import result


def _pulse(beat: Beat) -> _native._Pulse:
    return (
        beat.node,
        beat.generation,
        beat.declared,
        beat.undeclared,
        beat.gone,
        beat.running,
        beat.owner,
    )


class Ports(TurnBroker, TurnRegistry):
    def __init__(self, native: _native._RedisTurns) -> None:
        self._native: _native._RedisTurns | None = native

    @property
    def native(self) -> _native._RedisTurns:
        if self._native is None:
            raise RuntimeError("Redis turn backend closed")
        return self._native

    def close(self) -> None:
        self._native = None

    async def post(self, node: str, messages: Sequence[BrokerMessage]) -> None:
        batch = [(m.kind, m.sender, m.body, m.target, m.ref) for m in messages]
        await result(self.native.post(node, batch))

    async def inbox(self, node: str, block: float) -> TurnInbox:
        return _Inbox(self, node, block)

    async def acknowledge(self, node: str, ids: Sequence[str]) -> None:
        await result(self.native.acknowledge(node, list(ids)))

    async def connect(self) -> None:
        await result(self.native.connect())

    def connected(self) -> bool:
        return self._native is not None and self._native.connected()

    async def beat(self, beat: Beat) -> None:
        await result(self.native.beat(_pulse(beat)))

    async def beater(self) -> BeatWriter:
        return _Writer(self)

    async def view(self, forget_after_ms: int) -> RegistryView:
        return RegistryView(*await result(self.native.view(forget_after_ms)))

    async def forget_owner(self, node: str) -> None:
        await result(self.native.forget_owner(node))

    async def beats(
        self, members: Sequence[str], running: Sequence[tuple[str, Sequence[str]]]
    ) -> Beats:
        requests = [(node, list(turns)) for node, turns in running]
        return Beats(*await result(self.native.beats(list(members), requests)))

    async def holder(self, channel: str, room: str) -> str | None:
        return await result(self.native.holder(channel, room))

    async def hold(self, channel: str, room: str, member: str) -> None:
        await result(self.native.hold(channel, room, member))

    async def forget_holder(self, channel: str, room: str) -> None:
        await result(self.native.forget_holder(channel, room))

    async def claim_presence(self, channel_id: str, room_id: str, online: bool | None) -> bool:
        return await result(self.native.claim_presence(channel_id, room_id, online))


class _Inbox(TurnInbox):
    def __init__(self, ports: Ports, node: str, block: float) -> None:
        self._ports = ports
        self._node = node
        self._block = max(1, round(block * 1000)) / 1000
        self._reader: _native._RedisInbox | None = None

    async def read(self, last: str) -> list[InboxEntry]:
        if self._reader is None:
            self._reader = await result(self._ports.native.inbox(self._node, self._block))
        try:
            rows = await result(self._reader.read(last))
        except BaseException:
            # The SDK retries on this same inbox. Discard a blocked or broken socket.
            self._reader = None
            raise
        return [InboxEntry(key, BrokerMessage(*row) if row else None) for key, row in rows]

    async def close(self) -> None:
        self._reader = None


class _Writer(BeatWriter):
    def __init__(self, ports: Ports) -> None:
        self._ports = ports
        self._writer: _native._RedisWriter | None = None

    async def beat(self, beat: Beat) -> None:
        if self._writer is None:
            self._writer = await result(self._ports.native.beater())
        try:
            await result(self._writer.beat(_pulse(beat)))
        except BaseException:
            self._writer = None
            raise

    async def close(self) -> None:
        self._writer = None
