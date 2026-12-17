"""Group directory, mention metadata, reactions and quoted replies."""

import asyncio
from unittest.mock import AsyncMock, Mock, call

import pytest
from roomkit.models.delivery import InboundResult
from roomkit.sources.base import SourceStatus
from roomkit_providers.whatsapp.personal import (
    WhatsAppGroup,
    WhatsAppGroupMetadata,
    WhatsAppGroupParticipant,
    WhatsAppPersonalSourceProvider,
)
from roomkit_providers.whatsapp.personal import device as storage
from text_peer import ACCOUNT, GROUP, LID, PHONE, message, until


async def test_group_directory_on_demand_and_details_share_the_running_link(linked):
    device, peer = linked
    row = (GROUP, "Montréal", 10, False)
    peer.list_groups = Mock(side_effect=peer.close)
    peer.groups = [row, ("123-456@g.us", None, None, True)]
    groups = await device.list_groups()
    assert groups == [WhatsAppGroup(*row), WhatsAppGroup("123-456@g.us", None, None, True)]
    assert "Montréal" not in repr(groups) and GROUP not in repr(groups)
    peer.list_groups.assert_called_once_with()
    storage.Session.assert_called_once_with(device.directory, ACCOUNT, device_name="RoomKit")
    assert peer.finished
    peer.finished = False

    line = peer.open_line.return_value
    line.state, line.account, line.finished = "ready", ACCOUNT, True
    line.group_metadata = (row, "Planning", True, [(LID, True, False)])
    source = WhatsAppPersonalSourceProvider(device, groups=False, self_chat=True)
    listener = asyncio.create_task(source.start(AsyncMock()))
    try:
        await until(lambda: source.status == SourceStatus.CONNECTED)
        details = await device.get_group_metadata(groups[0].jid)
        assert details == WhatsAppGroupMetadata(
            *row, "Planning", True, (WhatsAppGroupParticipant(LID, True, False),)
        )
        assert details.size == 10 and len(details.participants) == 1
        assert LID not in repr(details.participants)
        line.load_group_metadata.assert_called_once_with(GROUP)
        line.close.assert_called_once_with()
        assert storage.Session.call_count == 2
        assert storage.Session.call_args.kwargs["text_groups"] is False
        assert not peer.finished and source.status == SourceStatus.CONNECTED
    finally:
        await source.stop()
        await listener


@pytest.mark.parametrize(
    "invalid", [PHONE, LID, "1:2@g.us", "１２@g.us", "123-@g.us", "1@broadcast"]
)
async def test_invalid_group_lookups_never_connect(linked, invalid):
    device, _ = linked
    with pytest.raises(ValueError, match="Invalid WhatsApp group"):
        await device.get_group_metadata(invalid)
    storage.Session.assert_not_called()


async def test_group_directory_rejects_changed_account_mismatch_and_unavailable(linked):
    device, peer = linked
    peer.groups = []
    peer.list_groups = Mock(side_effect=peer.close)
    assert await device.list_groups() == []
    peer.groups = None
    with pytest.raises(RuntimeError, match="Cannot load WhatsApp groups"):
        await device.list_groups()
    peer.load_group_metadata = Mock()
    peer.group_metadata = (("123@g.us", "Other", 1, False), None, False, [])
    with pytest.raises(RuntimeError, match="Cannot load WhatsApp group details"):
        await device.get_group_metadata(GROUP)
    peer.list_groups.side_effect = lambda: (device.directory / "account").write_text("15550003333")
    with pytest.raises(RuntimeError, match="Link the WhatsApp account again"):
        await device.list_groups()
    assert peer.finished


async def test_cancel_group_lookup_closes_pending_line(linked):
    device, peer = linked
    peer.list_groups = Mock()
    pending = asyncio.create_task(device.list_groups())
    await until(lambda: peer.list_groups.called)
    pending.cancel()
    with pytest.raises(asyncio.CancelledError):
        await pending
    assert peer.finished


@pytest.mark.parametrize("own", [True, False])
async def test_group_reaction_and_cleanup_stay_on_the_original_message(linked, own):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device, "wa", groups=True, own_group_messages=own)
    item = message("+" + ACCOUNT if own else LID, group=True, own=own)
    item.raw_jid = LID
    peer.inbox.append(item)
    peer.react_to_group = Mock(return_value=peer.pending)
    emit = AsyncMock(return_value=InboundResult())
    task = asyncio.create_task(source.start(emit))
    try:
        await until(lambda: emit.await_count == 1)
        text = emit.await_args.args[0]
        for emoji in ("👀", "", "👍"):
            assert (await source.react_to_group(text, emoji)).success
        assert peer.react_to_group.call_args_list == [
            call(GROUP, LID, "WA-IN", emoji) for emoji in ("👀", "", "👍")
        ]
        text.metadata["chat_jid"] = "999@g.us"
        assert not (await source.react_to_group(text, "❤️")).success
        assert peer.react_to_group.call_count == 3
        assert not peer.sent
    finally:
        await source.stop()
        await task


async def test_group_metadata_and_quoted_reply_keep_chat_and_author(linked):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device, "wa", groups=True)
    peer.reply_text = Mock(return_value=peer.pending)
    item = message(LID, group=True)
    item.mentioned_jids = [f"{ACCOUNT}@s.whatsapp.net"]
    item.mentions_self = True
    item.quoted_message_id = "previous"
    item.quoted_sender_jid = f"{ACCOUNT}@s.whatsapp.net"
    item.is_reply_to_assistant = True
    peer.inbox.append(item)
    emit = AsyncMock(return_value=InboundResult())
    listener = asyncio.create_task(source.start(emit))
    try:
        await until(lambda: emit.await_count == 1)
        incoming = emit.await_args.args[0]
        for key in (
            "mentioned_jids",
            "mentions_self",
            "quoted_message_id",
            "quoted_sender_jid",
            "is_reply_to_assistant",
        ):
            assert incoming.metadata[key] == getattr(item, key)
        assert incoming.sender_id == LID
        assert not (await source.reply_text(incoming, " ")).success
        assert not (
            await source.reply_text(incoming.model_copy(update={"channel_id": "other"}), "x")
        ).success
        result = await source.reply_text(incoming, "Bonjour !")
        assert result.success and result.provider_message_id == "WA-SENT"
        peer.reply_text.assert_called_once_with(GROUP, LID, "WA-IN", "Bonjour !")
        incoming.metadata["group_jid"] = "999@g.us"
        assert not (await source.reply_text(incoming, "wrong chat")).success
        peer.reply_text.assert_called_once()
        assert not peer.sent
    finally:
        await source.stop()
        await listener


@pytest.mark.parametrize("receive_own", [False, True])
async def test_own_group_quotes_are_independent_of_self_chat(linked, receive_own):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(
        device, "wa", groups=True, live_only=True, own_group_messages=receive_own
    )
    peer.reply_text = Mock(return_value=peer.pending)
    item = message("+" + ACCOUNT, group=True, own=True)
    item.raw_jid = LID
    peer.inbox.append(item)
    emit = AsyncMock(return_value=InboundResult())
    listener = asyncio.create_task(source.start(emit))
    try:
        await until(lambda: emit.await_count == 1)
        options = storage.Session.call_args.kwargs
        assert options["own_group_messages"] is receive_own and not options["self_chat"]
        incoming = emit.await_args.args[0]
        assert incoming.metadata["is_from_me"] is True
        assert not (
            await source.reply_text(incoming.model_copy(update={"sender_id": PHONE}), "x")
        ).success
        assert (await source.reply_text(incoming, "Hello")).success is receive_own
        if receive_own:
            peer.reply_text.assert_called_once_with(GROUP, LID, "WA-IN", "Hello")
        else:
            peer.reply_text.assert_not_called()
        assert not peer.sent
    finally:
        await source.stop()
        await listener


async def test_private_source_refuses_group_quote_and_never_falls_back_to_plain_text(running):
    source, peer, emit = running
    peer.inbox.append(message())
    await until(lambda: emit.await_count == 1)
    result = await source.reply_text(emit.await_args.args[0], "No")
    assert not result.success and result.error == "invalid_quote"
    assert not peer.sent


async def test_disabled_groups_block_actions_even_with_valid_group_metadata(running):
    source, peer, emit = running
    peer.reply_text = Mock()
    peer.react_to_group = Mock()
    peer.inbox.append(message(LID, group=True))
    await until(lambda: emit.await_count == 1)
    incoming = emit.await_args.args[0]
    assert (await source.reply_text(incoming, "No")).error == "invalid_quote"
    assert (await source.react_to_group(incoming, "👀")).error == "invalid_quote"
    peer.reply_text.assert_not_called()
    peer.react_to_group.assert_not_called()
    assert not peer.sent
