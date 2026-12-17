"""Temporary linked devices and running text sources."""

import asyncio
from unittest.mock import AsyncMock, Mock

import pytest
from roomkit.models.delivery import InboundResult
from roomkit.sources.base import SourceStatus
from roomkit_providers.whatsapp.personal import (
    WhatsAppDevice,
    WhatsAppPersonalSourceProvider,
)
from roomkit_providers.whatsapp.personal import device as storage
from text_peer import ACCOUNT, Peer, until


@pytest.fixture
def linked(monkeypatch, tmp_path):
    (tmp_path / "device.db").touch()
    (tmp_path / "account").write_text(ACCOUNT)
    peer = Peer()
    monkeypatch.setattr(storage, "Session", Mock(return_value=peer))
    return WhatsAppDevice(tmp_path), peer


@pytest.fixture
async def running(linked):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device, "wa")
    emit = AsyncMock(return_value=InboundResult())
    task = asyncio.create_task(source.start(emit))
    await until(lambda: source.status == SourceStatus.CONNECTED)
    try:
        yield source, peer, emit
    finally:
        await source.stop()
        await task
        assert peer.finished
        assert source.status == SourceStatus.STOPPED
