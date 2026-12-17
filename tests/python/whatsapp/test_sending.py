"""Text delivery, interactive buttons, activity, self chat and one-shot sends."""

import asyncio
from unittest.mock import AsyncMock, Mock

import pytest
from roomkit import RoomKit
from roomkit.channels import WebSocketChannel
from roomkit.models.delivery import InboundResult
from roomkit.models.event import MediaContent, RichContent, TextContent
from roomkit.sources.base import SourceStatus
from roomkit_providers.whatsapp.personal import (
    WhatsAppPersonalProvider,
    WhatsAppPersonalSourceProvider,
)
from roomkit_providers.whatsapp.personal import device as storage
from text_peer import ACCOUNT, GROUP, LID, PHONE, event, message, until


async def test_send_tracks_ack_and_rejects_unsupported_content_before_submission(running):
    source, peer, _ = running
    provider = WhatsAppPersonalProvider(source)
    for content in [
        TextContent(body=" \n"),
        MediaContent(url="https://example.org/photo", mime_type="image/png"),
    ]:
        result = await provider.send(event(content), PHONE)
        assert not result.success and result.metadata["retryable"] is False
    assert not peer.sent
    peer.pending.poll.side_effect = [None, ("acknowledged", "WA-OUT")]
    sent = await provider.send(event(RichContent(body="**OK**", plain_text="OK")), LID)
    assert sent.success and sent.provider_message_id == "WA-OUT"
    assert sent.metadata == {"status": "acknowledged", "sent_message_ids": ["WA-OUT"]}
    assert peer.sent == [(LID, "OK")]


async def test_roomkit_routes_reply_buttons_to_the_whatsapp_binding(linked):
    device, peer = linked
    peer.send_buttons = Mock(return_value=peer.pending)
    source = WhatsAppPersonalSourceProvider(device, "wa", self_chat=True)
    kit = RoomKit()
    kit.register_channel(WhatsAppPersonalProvider(source).channel())
    kit.register_channel(WebSocketChannel("host"))
    try:
        await kit.attach_source("wa", source, auto_restart=False)
        await until(lambda: source.status == SourceStatus.CONNECTED)
        await kit.create_room(room_id="room")
        await kit.attach_channel("room", "host")
        await kit.attach_channel("room", "wa", metadata={"phone_number": f"+{ACCOUNT}"})
        await kit.send_event(
            "room",
            "host",
            RichContent(body="Où ?", buttons=[{"text": "Québec", "callback_data": "qc"}]),
        )
        await until(lambda: peer.send_buttons.called)
        peer.send_buttons.assert_called_once_with(
            f"+{ACCOUNT}", "Où ?", [("Québec", "reply", "qc")]
        )
        assert not peer.sent
    finally:
        await kit.close()


async def test_roomkit_rich_buttons_preserve_callback_data_and_label(running):
    source, peer, emit = running
    peer.send_buttons = Mock(return_value=peer.pending)
    provider = WhatsAppPersonalProvider(source)
    caps = provider.channel().capabilities()
    assert caps.supports_buttons and caps.supports_quick_replies and caps.max_buttons == 3
    rich = RichContent(
        body="**Boisson ?**",
        plain_text="Boisson ?",
        buttons=[
            {"text": "Thé", "callback_data": "tea"},
            {"type": "postback", "label": "Café", "payload": "coffee"},
        ],
        quick_replies=["Eau"],
    )
    result = await provider.send(event(rich), PHONE)
    assert result.success and result.provider_message_id == "WA-SENT"
    peer.send_buttons.assert_called_once_with(
        PHONE,
        "Boisson ?",
        [("Thé", "reply", "tea"), ("Café", "reply", "coffee"), ("Eau", "reply", "Eau")],
    )
    tap = message()
    tap.body = "Thé"
    tap.button_reply = ("WA-SENT", "tea")
    peer.inbox.append(tap)
    await until(lambda: emit.await_count == 1)
    received = emit.await_args.args[0]
    assert received.content.body == "Thé"
    assert received.metadata["button_message_id"] == "WA-SENT"
    assert received.metadata["callback_data"] == "tea"
    assert "poll_id" not in received.metadata
    assert not peer.sent


async def test_link_and_reply_buttons_keep_their_action_and_order(running):
    source, peer, _ = running
    peer.send_buttons = Mock(return_value=peer.pending)
    url = "https://example.org/map?lang=fr&city=Qu%C3%A9bec#menu"
    card = RichContent(
        body="Restaurant ?",
        buttons=[
            {"text": "Menu", "url": url},
            {"text": "Oui", "callback_data": "yes"},
            {"type": "url", "label": "Site", "url": "https://example.org"},
        ],
    )
    assert (await WhatsAppPersonalProvider(source).send(event(card), PHONE)).success
    peer.send_buttons.assert_called_once_with(
        PHONE,
        "Restaurant ?",
        [("Menu", "url", url), ("Oui", "reply", "yes"), ("Site", "url", "https://example.org")],
    )
    assert not peer.sent


async def test_invalid_native_link_rejected_without_sending_text(running):
    source, peer, _ = running
    peer.send_buttons = Mock(side_effect=ValueError("invalid URL"))
    card = RichContent(body="Q", buttons=[{"text": "Open", "url": "file:///private"}])
    result = await source.send_rich(PHONE, card)
    assert not result.success and result.error == "invalid_content"
    assert not result.metadata["retryable"] and not peer.sent


async def test_unsupported_or_unconfirmed_buttons_never_resend_as_text(running):
    source, peer, _ = running
    peer.send_buttons = Mock(return_value=peer.pending)
    for button in [
        {"text": "Open", "url": "https://example.org", "callback_data": "reply"},
        {"type": "postback", "label": "Open", "url": "https://example.org"},
        {"text": "No id"},
        {"text": "No url", "url": None},
    ]:
        result = await source.send_rich(PHONE, RichContent(body="Q", buttons=[button]))
        assert not result.success and result.error == "unsupported_button"
    peer.send_buttons.assert_not_called()
    peer.pending.poll.return_value = ("unconfirmed", "WA-SENT")
    result = await source.send_rich(PHONE, RichContent(body="Q", quick_replies=["Yes", "No"]))
    assert not result.success
    peer.send_buttons.assert_called_once_with(
        PHONE, "Q", [("Yes", "reply", "Yes"), ("No", "reply", "No")]
    )
    assert not peer.sent


async def test_typing_is_best_effort_and_private_actions_require_self_chat(running):
    source, peer, _ = running
    provider = WhatsAppPersonalProvider(source)
    peer.send_typing = Mock(return_value=peer.pending)
    peer.pending.poll.return_value = ("sent", None)
    peer.pending.typing_route = "lid"
    await provider.send_typing(PHONE)
    assert source.last_typing_route == "lid"
    peer.send_typing.assert_called_once_with(PHONE, True)
    peer.pending.cancel.assert_called_once()
    assert await source.send_typing(PHONE) == "sent"
    peer.pending.poll.return_value = ("send_failed", None)
    peer.pending.typing_route = PHONE
    assert await source.send_typing(PHONE) == "send_failed"
    assert source.last_typing_route is None
    peer.pending.poll.return_value = ("timeout", None)
    assert await source.send_typing(PHONE) == "timeout"
    peer.send_typing.side_effect = RuntimeError("unavailable")
    assert await source.send_typing(PHONE, is_typing=False) == "unavailable"
    peer.send_typing.assert_called_with(PHONE, False)
    assert not (await source.send_self_poll("Pick?", ["A", "B"])).success
    assert not (await source.react_to_self("id", "👍")).success
    assert not peer.sent


async def test_self_chat_actions_and_single_choice_metadata(linked):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device, self_chat=True, live_only=True)
    peer.send_self_poll = Mock(return_value=peer.pending)
    peer.react_to_self = Mock(return_value=peer.pending)
    emit = AsyncMock(return_value=InboundResult())
    listener = asyncio.create_task(source.start(emit))
    try:
        await until(lambda: source.status == SourceStatus.CONNECTED)
        assert (await source.react_to_self("note", "❤️")).success
        peer.react_to_self.assert_called_once_with("note", "❤️")
        poll = await source.send_self_poll("Pick?", ["A", "B"])
        peer.send_self_poll.assert_called_once_with("Pick?", ["A", "B"])
        assert poll.success
        vote = message(f"+{ACCOUNT}", own=True)
        vote.body = "B"
        vote.poll_id = poll.provider_message_id
        peer.inbox.append(vote)
        await until(lambda: emit.await_count == 1)
        incoming = emit.await_args.args[0]
        assert incoming.metadata["poll_id"] == "WA-SENT"
        assert incoming.content.body == "B"
        (device.directory / "account").write_text("15550003333")
        assert not (await source.react_to_self("note", "👀")).success
        peer.react_to_self.assert_called_once()
    finally:
        await source.stop()
        await listener


@pytest.mark.parametrize("status", ["unconfirmed", "rejected", "send_failed", "unavailable"])
async def test_failed_sends_never_retry_or_claim_delivery(running, status):
    source, peer, _ = running
    peer.pending.poll.return_value = (status, "generated-id")
    result = await source.send_text(PHONE, "hello")
    assert not result.success and result.provider_message_id is None
    assert result.error == f"whatsapp_{status}" and result.metadata["retryable"] is False
    assert peer.sent == [(PHONE, "hello")]


async def test_cancelling_the_sender_drops_queued_work(running):
    source, peer, _ = running
    peer.pending.poll.return_value = None
    sender = asyncio.create_task(source.send_text(PHONE, "hello"))
    await asyncio.wait_for(peer.sent_event.wait(), 3)
    sender.cancel()
    with pytest.raises(asyncio.CancelledError):
        await sender
    peer.pending.cancel.assert_called_once()
    assert len(peer.sent) == 1


async def test_one_shot_has_no_inbound_source_and_releases_device(linked):
    device, peer = linked
    peer.send_text_once = Mock(return_value=peer.pending)
    peer.read_text = Mock(side_effect=AssertionError("no listener"))
    result = await device.send_text(PHONE, "one message")
    assert result.success and result.provider_message_id == "WA-SENT"
    storage.Session.assert_called_once_with(device.directory, ACCOUNT, device_name="RoomKit")
    peer.send_text_once.assert_called_once_with(PHONE, "one message")
    peer.read_text.assert_not_called()
    assert not peer.sent and peer.finished


@pytest.mark.parametrize("message_id", ["WA-OUT", None])
async def test_one_shot_partial_acknowledgement_needs_a_message_id(linked, message_id):
    device, peer = linked
    peer.send_text_once = Mock(return_value=peer.pending)
    peer.pending.poll.return_value = ("acknowledged_partial", message_id)
    result = await device.send_text(PHONE, "hello")
    assert result.success is (message_id is not None)
    assert result.provider_message_id == message_id
    if message_id:
        assert result.metadata == {
            "status": "acknowledged_partial",
            "sent_message_ids": [message_id],
        }
    else:
        assert result.metadata["retryable"] is False
    peer.send_text_once.assert_called_once_with(PHONE, "hello")
    peer.pending.cancel.assert_called_once()
    assert peer.finished


async def test_one_shot_rechecks_approval_after_connect(linked):
    device, peer = linked
    peer.send_text_once = Mock()
    for number in [LID, GROUP, "101"]:
        assert not (await device.send_text(number, "test")).success
    assert not (await device.send_text(PHONE, "  ")).success
    assert not (await device.send_text(PHONE, "test", can_send=lambda: False)).success
    storage.Session.assert_not_called()
    approved = Mock(side_effect=[True, False])
    result = await device.send_text(PHONE, "test", can_send=approved)
    assert not result.success and result.error == "access_ended"
    peer.send_text_once.assert_not_called()
    assert peer.finished
