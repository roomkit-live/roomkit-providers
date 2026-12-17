"""Scripted WhatsApp text session and messages shared by the offline tests."""

import asyncio
from collections import deque
from types import SimpleNamespace
from unittest.mock import Mock

from roomkit.models.enums import ChannelType
from roomkit.models.event import EventSource, RoomEvent

PHONE = "+12025550123"
LID = "333333333333333@lid"
GROUP = "120363000000000@g.us"
ACCOUNT = "15550002222"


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
