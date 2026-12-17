"""Voice note submission and opt-in downloads for group and private messages."""

import asyncio
from unittest.mock import AsyncMock, Mock, call

import pytest
from roomkit.models.delivery import InboundResult
from roomkit_providers.whatsapp.personal import WhatsAppPersonalSourceProvider
from roomkit_providers.whatsapp.personal import device as storage
from text_peer import GROUP, LID, PHONE, message, until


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


async def test_private_download_discards_bytes_if_account_changes_while_waiting(linked):
    device, peer = linked
    source = WhatsAppPersonalSourceProvider(device, "wa", private_media=True)
    item = message(LID)
    item.media_kind = "photo"
    peer.inbox.append(item)
    pending = Mock()

    def finish_after_relink():
        (device.directory / "account").write_text("15550003333")
        return b"previous account"

    pending.poll.side_effect = finish_after_relink
    peer.download_private_media = Mock(return_value=pending)
    emit = AsyncMock(return_value=InboundResult())
    task = asyncio.create_task(source.start(emit))
    try:
        await until(lambda: emit.await_count == 1)
        with pytest.raises(RuntimeError, match="Link the WhatsApp account again"):
            await source.download_private_media(emit.await_args.args[0])
        peer.download_private_media.assert_called_once_with(LID, LID, "WA-IN", "photo")
        pending.cancel.assert_called_once()
    finally:
        await source.stop()
        await task
