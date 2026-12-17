"""Offline checks of the installed package, including a full RoomKit conversation."""

import asyncio
import runpy
import sys
from collections import deque
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock, call

import pytest
from roomkit import HookTrigger, RoomKit
from roomkit.channels import WebSocketChannel, WhatsAppPersonalChannel
from roomkit.channels.ai import AIChannel
from roomkit.models.delivery import InboundResult
from roomkit.models.enums import ChannelType
from roomkit.models.event import EventSource, MediaContent, RichContent, RoomEvent, TextContent
from roomkit.providers.ai.mock import MockAIProvider
from roomkit.sources.base import SourceStatus
from roomkit_providers.whatsapp.personal import (
    WhatsAppDevice,
    WhatsAppGroup,
    WhatsAppGroupMetadata,
    WhatsAppGroupParticipant,
    WhatsAppPersonalProvider,
    WhatsAppPersonalSourceProvider,
)
from roomkit_providers.whatsapp.personal import device as storage

PHONE = "+12025550123"
LID = "333333333333333@lid"
GROUP = "120363000000000@g.us"
ACCOUNT = "15550002222"
EXAMPLE = Path(__file__).parents[3] / "examples" / "whatsapp_personal.py"


class Peer:
    state = "ready"
    finished = False
    failure = None
    account = ACCOUNT

    def __init__(self):
        self.inbox = deque()
        self.sent = []
        self.sent_event = asyncio.Event()
        self.pending = Mock()
        self.pending.poll.return_value = ("acknowledged", "WA-SENT")
        self.open_line = Mock()

    def read_text(self):
        return self.inbox.popleft() if self.inbox else None

    def send_text(self, to, body):
        self.sent.append((to, body))
        self.sent_event.set()
        return self.pending

    def close(self):
        self.finished = True


def message(sender_id=PHONE, *, group=False, message_id="WA-IN", offline=False, own=False):
    raw = sender_id[1:] + "@s.whatsapp.net" if sender_id.startswith("+") else sender_id
    return SimpleNamespace(
        sender_id=sender_id,
        raw_jid=raw,
        chat_jid=GROUP if group else raw,
        is_group=group,
        media_kind=None,
        mentioned_jids=[],
        mentions_self=False,
        quoted_message_id=None,
        quoted_sender_jid=None,
        is_reply_to_assistant=False,
        is_from_me=own,
        is_offline=offline,
        message_id=message_id,
        poll_id=None,
        button_reply=None,
        timestamp=1788840000,
        push_name="Chloé",
        body="  Allô 👋\n",
    )


def event(content):
    return RoomEvent(
        room_id="room",
        source=EventSource(channel_id="ai", channel_type=ChannelType.AI),
        content=content,
    )


async def until(check):
    async with asyncio.timeout(3):
        while not check():  # noqa: ASYNC110 - polling the test double
            await asyncio.sleep(0.005)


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


async def test_private_recording_and_voice_note_wait_for_the_right_result(running):
    source, peer, _ = running
    peer.send_voice_note = Mock(return_value=peer.pending)
    peer.send_recording = Mock(return_value=peer.pending)
    note = b"\x02\x01" * 2400
    for bad, rate in [(b"", 24000), (b"x", 16000), (note, 44100), (bytes(1920002), 8000)]:
        assert not (await source.send_voice_note(PHONE, bad, sample_rate=rate)).success
    assert not (await source.send_voice_note(GROUP, note)).success
    assert await source.send_recording(GROUP) == "unavailable"
    peer.send_voice_note.assert_not_called()
    peer.send_recording.assert_not_called()
    peer.pending.poll.return_value = ("sent", None)
    assert await source.send_recording(LID) == "sent"
    assert await source.send_recording(LID, is_recording=False) == "sent"
    assert peer.send_recording.call_args_list == [call(LID, True), call(LID, False)]
    peer.pending.poll.return_value = ("acknowledged", "voice-id")
    result = await source.send_voice_note(LID, note)
    assert result.success and result.provider_message_id == "voice-id"
    peer.send_voice_note.assert_called_once_with(LID, note, 24000)
    for status in ("upload_failed", "unconfirmed"):
        peer.pending.poll.return_value = (status, None)
        result = await source.send_voice_note(PHONE, note, sample_rate=16000)
        assert not result.success and result.error == "whatsapp_" + status
    assert peer.send_voice_note.call_count == 3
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


@pytest.mark.parametrize("self_chat", [False, True])
def test_example_declining_keeps_the_device_offline(linked, monkeypatch, self_chat):
    device, _ = linked
    args = ["--self-chat"] if self_chat else []
    monkeypatch.setattr(sys, "argv", [str(EXAMPLE), str(device.directory), *args])
    responses = [] if self_chat else [PHONE]
    monkeypatch.setattr("builtins.input", Mock(side_effect=[*responses, "hello", "cancel"]))
    runpy.run_path(str(EXAMPLE), run_name="__main__")
    storage.Session.assert_not_called()


@pytest.mark.parametrize("own", [False, True])
@pytest.mark.parametrize("mode", ["TYPE", "SEND"])
def test_typing_check_sends_only_the_confirmed_sequence(linked, monkeypatch, capsys, own, mode):
    device, peer = linked
    target = f"+{ACCOUNT}" if own else PHONE
    args = ["--self-chat"] if own else []
    monkeypatch.setattr(sys, "argv", [str(EXAMPLE), str(device.directory), "--typing-test", *args])
    answers = [] if own else [PHONE]
    monkeypatch.setattr("builtins.input", Mock(side_effect=[*answers, "cancel"]))
    runpy.run_path(str(EXAMPLE), run_name="__main__")
    storage.Session.assert_not_called()

    sleep = asyncio.sleep

    async def fast_sleep(delay):
        await sleep(0 if delay == 4 else delay)

    monkeypatch.setattr(asyncio, "sleep", fast_sleep)
    monkeypatch.setattr("builtins.input", Mock(side_effect=[*answers, mode]))
    events = Mock()
    events.send_text.side_effect = peer.send_text
    events.send_typing.return_value.poll.return_value = ("sent", None)
    events.send_typing.return_value.typing_route = "pn" if own else "lid"
    peer.send_text = events.send_text
    peer.send_typing = events.send_typing
    peer.inbox.append(message())
    runpy.run_path(str(EXAMPLE), run_name="__main__")
    expected = [call.send_typing(target, True)] * 3 + [call.send_typing(target, False)]
    if mode == "SEND":
        expected = [call.send_text(target, "START"), *expected, call.send_text(target, "END")]
    assert events.method_calls == expected
    assert peer.finished
    shown = capsys.readouterr().out
    assert "Allô" not in shown and "Chloé" not in shown
    assert shown.count("composing local write: sent") == 3
    assert shown.count("route=pn" if own else "route=lid") == 4
    assert "paused local write: sent" in shown
    assert ("START server result: acknowledged" in shown) == (mode == "SEND")
    assert ("END server result: acknowledged" in shown) == (mode == "SEND")


@pytest.mark.parametrize("failed", ["START", "END"])
async def test_typing_markers_never_retry_an_unconfirmed_message(linked, capsys, failed):
    device, peer = linked
    example = runpy.run_path(str(EXAMPLE))
    outcomes = [("unconfirmed", None)]
    if failed == "END":
        outcomes.insert(0, ("acknowledged", "sent"))
    peer.pending.poll.side_effect = outcomes
    peer.send_typing = Mock()
    peer.send_typing.return_value.poll.return_value = ("send_failed", None)
    await example["check_typing"](device, PHONE, markers=True)
    expected = [(PHONE, "START")]
    if failed == "START":
        peer.send_typing.assert_not_called()
    else:
        expected.append((PHONE, "END"))
        assert peer.send_typing.call_args_list == [call(PHONE, True), call(PHONE, False)]
    assert peer.finished and peer.sent == expected
    assert f"{failed} unconfirmed" in capsys.readouterr().out


def test_group_directory_example_never_sends_or_loads_members(linked, monkeypatch, capsys):
    device, peer = linked
    peer.list_groups = Mock(side_effect=peer.close)
    peer.groups = [(GROUP, "Montréal", 5, False)]
    monkeypatch.setattr(sys, "argv", [str(EXAMPLE), str(device.directory), "--list-groups"])
    runpy.run_path(str(EXAMPLE), run_name="__main__")
    assert f"Group 'Montréal' (5 members) {GROUP}" in capsys.readouterr().out
    assert peer.finished and not peer.sent


async def test_group_listener_displays_only_selected_group_signals(linked, capsys):
    device, peer = linked
    example = runpy.run_path(str(EXAMPLE))
    other = message(group=True)
    other.chat_jid = "999@g.us"
    selected = message(group=True)
    selected.mentions_self = True
    selected.quoted_message_id = "original"
    peer.inbox.extend([other, message(), selected])
    task = asyncio.create_task(example["listen"](device, group=GROUP))
    try:
        await until(lambda: not peer.inbox)
        options = storage.Session.call_args.kwargs
        assert options["text_groups"] and options["live_only"] and not options["self_chat"]
        shown = capsys.readouterr().out
        assert shown.count("received") == 1
        assert "Group text (mentioned) (quoted reply)" in shown
        for private in (GROUP, ACCOUNT, PHONE[1:], "Allô", selected.push_name, "original"):
            assert private not in shown
    finally:
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
    assert peer.finished and not peer.sent


@pytest.mark.parametrize("show_text", [False, True])
async def test_listening_does_not_send_or_expose_private_fields(linked, capsys, show_text):
    device, peer = linked
    example = runpy.run_path(str(EXAMPLE))
    first = message()
    peer.inbox.append(first)
    task = asyncio.create_task(example["listen"](device, show_text=show_text))
    try:
        await until(lambda: not peer.inbox)
        storage.Session.assert_called_once_with(
            device.directory,
            ACCOUNT,
            device_name="RoomKit",
            text_groups=False,
            live_only=True,
            self_chat=True,
            own_group_messages=False,
            group_media=False,
        )
        peer.inbox.append(message(LID, message_id="WA-NEW"))
        await until(lambda: not peer.inbox)
        shown = capsys.readouterr().out
        assert shown.count("Private text received") == 2
        assert (repr(first.body) in shown) == show_text
        if not show_text:
            assert "Allô" not in shown
        for private in (ACCOUNT, PHONE[1:], LID, first.push_name, first.message_id):
            assert private not in shown
    finally:
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
    assert peer.finished and not peer.sent


@pytest.mark.parametrize("self_only", [False, True])
async def test_listener_accepts_my_notes_and_can_hide_other_chats(linked, capsys, self_only):
    device, peer = linked
    example = runpy.run_path(str(EXAMPLE))
    note = message(f"+{ACCOUNT}", own=True)
    note.body = "memo"
    peer.inbox.extend([message(), note])
    task = asyncio.create_task(example["listen"](device, self_only=self_only, show_text=True))
    try:
        await until(lambda: not peer.inbox)
        shown = capsys.readouterr().out
        assert "Note to self received ('memo')" in shown
        assert ("Allô" in shown) != self_only
        assert ACCOUNT not in shown
    finally:
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
    assert peer.finished and not peer.sent


async def test_button_example_waits_for_the_exact_card_and_ignores_text(linked, capsys):
    device, peer = linked
    example = runpy.run_path(str(EXAMPLE))
    peer.send_buttons = Mock(return_value=peer.pending)
    own = f"+{ACCOUNT}"
    task = asyncio.create_task(example["exchange"](device, own, "Which city?", buttons=True))
    await until(lambda: peer.send_buttons.called)
    peer.send_buttons.assert_called_once_with(
        own, "Which city?", [(city, "reply", city) for city in ("Montréal", "Québec", "Ottawa")]
    )
    for mid, button in [("text", None), ("old", "old"), ("tap", "WA-SENT")]:
        item = message(own, own=True, message_id=mid)
        item.body = "Québec" if mid == "tap" else "ignored"
        item.button_reply = (button, item.body) if button else None
        peer.inbox.append(item)
    await asyncio.wait_for(task, 3)
    output = capsys.readouterr().out
    assert "Received 'Québec'" in output and "ignored" not in output
    assert peer.finished and not peer.sent


async def test_example_waits_for_a_new_note_and_skips_its_own_send(linked, capsys):
    device, peer = linked
    example = runpy.run_path(str(EXAMPLE))
    recipient = f"+{ACCOUNT}"
    task = asyncio.create_task(example["exchange"](device, recipient, "test"))
    await asyncio.wait_for(peer.sent_event.wait(), 3)
    echo = message(recipient, message_id="WA-SENT", own=True)
    echo.body = "echo"
    note = message(recipient, own=True)
    note.body = "from phone"
    peer.inbox.extend([echo, message(), note])
    await asyncio.wait_for(task, 3)
    assert storage.Session.call_args.kwargs["self_chat"] is True
    assert peer.sent == [(recipient, "test")]
    shown = capsys.readouterr().out
    assert "from phone" in shown and "echo" not in shown and "Allô" not in shown
    assert peer.finished


async def test_example_sends_once_and_shows_only_a_new_private_reply(linked, capsys):
    device, peer = linked
    example = runpy.run_path(str(EXAMPLE))
    previous = message()
    previous.body = "earlier"
    peer.inbox.append(previous)
    task = asyncio.create_task(example["exchange"](device, PHONE, "hello"))
    await asyncio.wait_for(peer.sent_event.wait(), 3)
    other = message(LID)
    other.body = "unrelated"
    peer.inbox.extend([other, message()])
    await asyncio.wait_for(task, 3)
    assert peer.sent == [(PHONE, "hello")]
    shown = capsys.readouterr().out
    assert "Allô" in shown and "unrelated" not in shown and "earlier" not in shown
    assert peer.finished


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


@pytest.mark.parametrize("kind", ["photo", "voice"])
async def test_fetch_only_after_explicit_request_on_this_session(linked, kind):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device, "wa", groups=True, group_media=True)
    emit = AsyncMock(return_value=InboundResult())
    item = message(LID, group=True)
    item.media_kind, item.body, item.is_reply_to_assistant = kind, "", True
    peer.inbox.append(item)
    pending = Mock()
    pending.poll.side_effect = [None, b"verified bytes"]
    peer.download_group_media = Mock(return_value=pending)
    task = asyncio.create_task(source.start(emit))
    try:
        await until(lambda: emit.await_count == 1)
        msg = emit.await_args.args[0]
        assert storage.Session.call_args.kwargs["group_media"]
        assert msg.metadata["group_media"] == kind
        assert msg.content.body == "" and msg.metadata["is_reply_to_assistant"]
        for update in ({"is_offline": True}, {"chat_jid": "23@g.us"}, {"is_group": False}):
            changed = msg.model_copy(update={"metadata": {**msg.metadata, **update}})
            with pytest.raises(ValueError):
                await source.download_group_media(changed)
        peer.download_group_media.assert_not_called()
        assert await source.download_group_media(msg) == b"verified bytes"
        peer.download_group_media.assert_called_once_with(GROUP, LID, "WA-IN", kind)
        pending.cancel.assert_called_once()
        pending.poll.side_effect = None
        pending.poll.return_value = None
        waiting = asyncio.create_task(source.download_group_media(msg))
        await until(lambda: pending.poll.call_count == 3)
        waiting.cancel()
        with pytest.raises(asyncio.CancelledError):
            await waiting
        assert pending.cancel.call_count == 2
    finally:
        await source.stop()
        await task


@pytest.mark.parametrize("kind", ["photo", "voice"])
async def test_private_media_needs_separate_opt_in_and_live_incoming_message(linked, kind):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device, "wa", private_media=True)
    emit = AsyncMock(return_value=InboundResult())
    item = message(LID)
    item.media_kind, item.body = kind, ""
    peer.inbox.append(item)
    pending = Mock()
    pending.poll.side_effect = [None, b"verified bytes"]
    peer.download_private_media = Mock(return_value=pending)
    task = asyncio.create_task(source.start(emit))
    try:
        await until(lambda: emit.await_count == 1)
        options = storage.Session.call_args.kwargs
        assert (
            options["private_media"] and not options["text_groups"] and not options["group_media"]
        )
        msg = emit.await_args.args[0]
        assert msg.metadata["private_media"] == kind and "group_media" not in msg.metadata
        assert not msg.content.body and "is_reply_to_assistant" not in msg.metadata
        with pytest.raises(ValueError):
            await source.download_group_media(msg)
        for update in (
            {"is_offline": True},
            {"is_from_me": True},
            {"is_group": True},
            {"group_jid": GROUP},
            {"chat_jid": GROUP},
            {"raw_jid": ""},
            {"group_media": kind},
            {"private_media": "video"},
        ):
            changed = msg.model_copy(update={"metadata": {**msg.metadata, **update}})
            with pytest.raises(ValueError):
                await source.download_private_media(changed)
        with pytest.raises(ValueError):
            await source.download_private_media(msg.model_copy(update={"channel_id": "other"}))
        peer.download_private_media.assert_not_called()
        assert await source.download_private_media(msg) == b"verified bytes"
        peer.download_private_media.assert_called_once_with(LID, LID, "WA-IN", kind)
        pending.cancel.assert_called_once()
    finally:
        await source.stop()
        await task


async def test_disabled_private_download_never_reaches_session(running):
    source, peer, emit = running
    peer.download_private_media = Mock()
    peer.inbox.append(message(LID))
    await until(lambda: emit.await_count == 1)
    msg = emit.await_args.args[0]
    msg.metadata["private_media"] = "photo"
    with pytest.raises(ValueError):
        await source.download_private_media(msg)
    peer.download_private_media.assert_not_called()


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
