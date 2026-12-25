"""Text source lifecycle, incoming messages and routing through RoomKit."""

import asyncio
from unittest.mock import AsyncMock, Mock, call

import pytest
from roomkit import HookTrigger, RoomKit
from roomkit.channels import WhatsAppPersonalChannel
from roomkit.channels.ai import AIChannel
from roomkit.models.delivery import InboundResult
from roomkit.models.event import TextContent
from roomkit.providers.ai.mock import MockAIProvider
from roomkit.sources.base import SourceStatus
from roomkit_providers.whatsapp.personal import (
    WhatsAppDevice,
    WhatsAppPersonalProvider,
    WhatsAppPersonalSourceProvider,
)
from roomkit_providers.whatsapp.personal import device as storage
from text_peer import ACCOUNT, GROUP, LID, PHONE, Peer, event, message, until


async def test_source_is_opt_in_and_preserves_inbound_fields_and_health(linked):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device, "wa")
    provider = WhatsAppPersonalProvider(source)
    assert source.status == SourceStatus.STOPPED
    result = await provider.send(event(TextContent(body="hello")), PHONE)
    assert not result.success and result.metadata["retryable"] is False
    storage.Session.assert_not_called()
    peer.inbox.append(message(LID, offline=True))
    emit = AsyncMock(return_value=InboundResult())
    task = asyncio.create_task(source.start(emit))
    await until(lambda: emit.await_count == 1)
    storage.Session.assert_called_once_with(
        device.directory,
        ACCOUNT,
        device_name="RoomKit",
        text_groups=False,
        live_only=False,
        self_chat=False,
        own_group_messages=False,
        group_media=False,
    )
    inbound = emit.await_args.args[0]
    assert inbound.external_id == "WA-IN" and inbound.channel_id == "wa"
    assert inbound.provider_message_id == "WA-IN"
    assert inbound.idempotency_key == f"{LID}:{LID}:WA-IN"
    assert inbound.sender_id == LID and inbound.content.body == "  Allô 👋\n"
    assert inbound.metadata == {
        "group_jid": "",
        "raw_jid": LID,
        "chat_jid": LID,
        "chat_id": LID.split("@")[0],
        "is_group": False,
        "is_offline": True,
        "is_from_me": False,
        "timestamp": "1788840000",
        "push_name": "Chloé",
    }
    assert (await source.healthcheck()).messages_received == 1
    await provider.close()
    assert not peer.finished and not peer.sent
    await source.stop()
    await task
    assert peer.finished


async def test_receive_without_an_agent_across_reconnect_and_replay(linked):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device, "wa")
    kit = RoomKit()
    kit.register_channel(WhatsAppPersonalProvider(source).channel())
    rooms = []

    @kit.hook(HookTrigger.ON_ROOM_CREATED)
    async def remember_room(event, ctx):
        rooms.append(ctx.room.id)

    async def received(count):
        async with asyncio.timeout(30):
            while (await source.healthcheck()).messages_received < count:  # noqa: ASYNC110
                await asyncio.sleep(0.01)

    try:
        peer.inbox.append(message(offline=True))
        await kit.attach_source("wa", source, auto_restart=False)
        await received(1)
        peer.state = "reconnecting"
        await until(lambda: source.status == SourceStatus.RECONNECTING)
        replay = message()
        fresh = message(message_id="WA-NEW")
        fresh.body = "Deuxième message."
        peer.inbox.extend([replay, fresh])
        peer.state = "ready"
        await received(3)
        assert len(rooms) == 1
        events = await kit.get_timeline(rooms[0])
        texts = [event.content.body for event in events if isinstance(event.content, TextContent)]
        assert texts == [replay.body, fresh.body]
        assert not peer.sent
        await kit.detach_source("wa")
        assert peer.finished and source.status == SourceStatus.STOPPED
    finally:
        await kit.close()


async def test_shared_device_does_not_reopen_link_or_lose_account_guard(linked, running):
    device, peer = linked
    assert device.connect() is peer.open_line.return_value
    peer.open_line.assert_called_once()
    assert storage.Session.call_count == 1
    (device.directory / "account").write_text("15550003333")
    with pytest.raises(RuntimeError, match="again"):
        device.connect()
    peer.open_line.assert_called_once()


async def test_disconnect_blocks_sends_until_ready(running):
    source, peer, _ = running
    peer.state = "reconnecting"
    await until(lambda: source.status == SourceStatus.RECONNECTING)
    result = await source.send_text(PHONE, "hello")
    assert not result.success and not peer.sent
    peer.state = "ready"
    await until(lambda: source.status == SourceStatus.CONNECTED)
    assert (await source.send_text(PHONE, "hello")).success


async def test_source_cleans_up_on_error_and_can_restart(linked):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device)
    peer.inbox.append(message())
    with pytest.raises(RuntimeError, match="source failed") as error:
        await source.start(AsyncMock(side_effect=RuntimeError(f"private {PHONE}")))
    assert source.status == SourceStatus.ERROR
    assert PHONE not in str(error.value) and PHONE not in (await source.healthcheck()).error
    assert peer.finished
    next_peer = Peer()
    storage.Session.return_value = next_peer
    task = asyncio.create_task(source.start(AsyncMock()))
    await until(lambda: source.status == SourceStatus.CONNECTED)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task
    assert next_peer.finished and source.status == SourceStatus.STOPPED


async def test_missing_native_identity_never_pairs_or_opens_a_second_session(tmp_path):
    with pytest.raises(ValueError):
        storage.Session(tmp_path, text_groups=False)
    (tmp_path / "device.db").touch()
    (tmp_path / "account").write_text(ACCOUNT)
    device = WhatsAppDevice(tmp_path)
    source = WhatsAppPersonalSourceProvider(device)
    async with asyncio.timeout(5):
        with pytest.raises(RuntimeError, match="unlinked"):
            await source.start(AsyncMock())
    assert (tmp_path / "account").read_text() == ACCOUNT


@pytest.mark.parametrize("generic_channel", [False, True])
async def test_roomkit_answers_each_private_sender_and_the_group_in_place(linked, generic_channel):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device, "wa", groups=True)
    provider = WhatsAppPersonalProvider(source)
    kit = RoomKit()
    channel = (
        WhatsAppPersonalChannel("wa", provider=provider) if generic_channel else provider.channel()
    )
    kit.register_channel(channel)
    kit.register_channel(AIChannel("ai", provider=MockAIProvider(responses=["ok"])))
    rooms = []

    @kit.hook(HookTrigger.ON_ROOM_CREATED)
    async def agent_joins(event, ctx):
        rooms.append(ctx.room.id)
        await kit.attach_channel(ctx.room.id, "ai")

    try:
        await kit.attach_source("wa", source, auto_restart=False)
        # Allow for RoomKit's first room and agent initialization on a cold interpreter.
        async with asyncio.timeout(30):
            for index, (sender, group) in enumerate(
                [(PHONE, False), (PHONE, True), (LID, True), (LID, False)]
            ):
                peer.sent_event.clear()
                peer.inbox.append(message(sender, group=group, message_id=f"in-{index}"))
                await peer.sent_event.wait()
        peer.inbox.append(message(LID, message_id="in-3"))
        async with asyncio.timeout(3):
            while (await source.healthcheck()).messages_received < 5:  # noqa: ASYNC110
                await asyncio.sleep(0.01)
        assert (await source.healthcheck()).messages_received == 5
        assert peer.sent == [(PHONE, "ok"), (GROUP, "ok"), (GROUP, "ok"), (LID, "ok")]
        assert len(rooms) == 3
        assert storage.Session.call_args.kwargs["text_groups"] is True
    finally:
        await kit.close()
    assert peer.finished


async def test_roomkit_answers_a_self_note_once_on_its_own_number(linked):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device, "wa", live_only=True, self_chat=True)
    kit = RoomKit()
    kit.register_channel(WhatsAppPersonalProvider(source).channel())
    kit.register_channel(AIChannel("ai", provider=MockAIProvider(responses=["Salut !"])))

    @kit.hook(HookTrigger.ON_ROOM_CREATED)
    async def agent_joins(event, ctx):
        await kit.attach_channel(ctx.room.id, "ai")

    async def notes_only(message):
        if message.metadata.get("is_from_me") is True:
            return await kit.process_inbound(message)
        return InboundResult()

    listener = asyncio.create_task(source.start(notes_only))
    try:
        note = message(f"+{ACCOUNT}", own=True)
        note.raw_jid = note.chat_jid = "111111111111111@lid"
        peer.inbox.extend([message(PHONE), note, note])
        async with asyncio.timeout(30):
            await peer.sent_event.wait()
            while (await source.healthcheck()).messages_received < 3:  # noqa: ASYNC110
                await asyncio.sleep(0.01)
        assert storage.Session.call_args.kwargs["self_chat"] is True
        assert peer.sent == [(f"+{ACCOUNT}", "Salut !")]
    finally:
        await source.stop()
        await listener
        await kit.close()
    assert peer.finished


async def test_read_receipts_follow_the_delivered_message_and_exclude_own_texts(running):
    source, peer, emit = running
    peer.mark_read = Mock(return_value=peer.pending)
    peer.pending.poll.return_value = ("sent", None)
    tap = message(LID, message_id="WA-TAP")
    tap.button_reply = ("WA-CARD", "tea")
    peer.inbox.extend(
        [
            message(LID),
            message(LID, group=True),
            message(PHONE, offline=True),
            tap,
            message(own=True),
        ]
    )
    await until(lambda: emit.await_count == 5)
    *received, own = [args.args[0] for args in emit.await_args_list]
    for original in received:
        assert await source.mark_read(original) == "sent"
    raw = PHONE[1:] + "@s.whatsapp.net"
    expected = [
        call(LID, LID, "WA-IN"),
        call(GROUP, LID, "WA-IN"),
        call(raw, raw, "WA-IN"),
        call(LID, LID, "WA-TAP"),
    ]
    assert peer.mark_read.call_args_list == expected
    other = received[0].model_copy(update={"channel_id": "another"})
    for refused in (own, other):
        assert await source.mark_read(refused) == "unavailable"
    assert peer.mark_read.call_args_list == expected
    # The native session refuses a message that it did not deliver.
    peer.mark_read.side_effect = ValueError("unknown")
    assert await source.mark_read(received[0]) == "unavailable"
    assert not peer.sent
    await source.stop()
    assert await source.mark_read(received[0]) == "unavailable"


async def test_delivery_receipts_and_offline_grace_are_opt_in(linked):
    device, _ = linked
    for options in ({}, {"delivery_receipts": True, "offline_grace": 3600}):
        source = WhatsAppPersonalSourceProvider(device, **options)
        listener = asyncio.create_task(source.start(AsyncMock()))
        await until(lambda source=source: source.status == SourceStatus.CONNECTED)
        await source.stop()
        await listener
        used = storage.Session.call_args.kwargs
        assert {k: used[k] for k in ("delivery_receipts", "offline_grace") if k in used} == options


async def test_private_reactions_bind_to_incoming_chat_and_sender_without_self_chat(running):
    source, peer, emit = running
    peer.react_to_private = Mock(return_value=peer.pending)
    peer.inbox.append(message(LID))
    await until(lambda: emit.await_count == 1)
    original = emit.await_args.args[0]
    for changes in (
        {"is_from_me": True},
        {"is_offline": True},
        {"is_group": True},
        {"chat_jid": GROUP},
        {"group_jid": GROUP},
        {"raw_jid": ""},
        {"button_message_id": "id"},
        {"callback_data": "0"},
        {"poll_id": "poll"},
    ):
        altered = original.model_copy(update={"metadata": {**original.metadata, **changes}})
        assert not (await source.react_to_private(altered, "👀")).success
    other = original.model_copy(update={"channel_id": "another"})
    assert not (await source.react_to_private(other, "👀")).success
    peer.react_to_private.assert_not_called()
    for emoji in ("👀", ""):
        assert (await source.react_to_private(original, emoji)).success
    assert peer.react_to_private.call_args_list == [
        call(LID, LID, "WA-IN", "👀"),
        call(LID, LID, "WA-IN", ""),
    ]
