"""Exercise the WhatsApp example against a scripted device and captured console."""

import asyncio
import os
import runpy
import sys
from pathlib import Path
from unittest.mock import Mock, call

import pytest
from roomkit_providers.whatsapp.personal import device as storage
from text_peer import ACCOUNT, GROUP, LID, PHONE, message, until

EXAMPLE = (
    Path(os.environ.get("ROOMKIT_EXAMPLES_DIR", Path(__file__).parents[4] / "roomkit-examples"))
    / "python/messaging/whatsapp"
    / "whatsapp_personal.py"
)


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
