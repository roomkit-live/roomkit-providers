"""RoomKit text transport for an explicitly opened WhatsApp linked device."""

from __future__ import annotations

import asyncio
from collections.abc import Callable

from roomkit.channels import TransportChannel
from roomkit.models import (
    ChannelCapabilities,
    ChannelMediaType,
    ChannelType,
    InboundMessage,
    ProviderResult,
    RichContent,
    RoomEvent,
    TextContent,
)
from roomkit.providers.whatsapp import WhatsAppProvider
from roomkit.sources import BaseSourceProvider, EmitCallback, SourceStatus

from ..._native import _WhatsAppIncomingText as IncomingText
from ..._native import _WhatsAppPendingText as PendingText
from ..._native import _WhatsAppSession as Session
from .device import WhatsAppDevice


def _inbound(channel_id: str, message: IncomingText) -> InboundMessage:
    button = message.button_reply
    context = {}
    if message.is_group:
        context = {
            "mentioned_jids": message.mentioned_jids,
            "mentions_self": message.mentions_self,
            "quoted_message_id": message.quoted_message_id,
            "quoted_sender_jid": message.quoted_sender_jid,
            "is_reply_to_assistant": message.is_reply_to_assistant,
        }
        if message.media_kind:
            context["group_media"] = message.media_kind
    elif kind := getattr(message, "media_kind", None):
        context["private_media"] = kind
    return InboundMessage(
        channel_id=channel_id,
        sender_id=message.sender_id,
        external_id=message.message_id,
        provider_message_id=message.message_id,
        idempotency_key=f"{message.chat_jid}:{message.raw_jid}:{message.message_id}",
        content=TextContent(body=message.body),
        metadata={
            "raw_jid": message.raw_jid,
            "chat_jid": message.chat_jid,
            "chat_id": message.chat_jid.partition("@")[0],
            "group_jid": message.chat_jid if message.is_group else "",
            "is_from_me": message.is_from_me,
            "is_group": message.is_group,
            "is_offline": message.is_offline,
            **context,
            **({"poll_id": message.poll_id} if message.poll_id else {}),
            **({"button_message_id": button[0], "callback_data": button[1]} if button else {}),
            "push_name": message.push_name,
            "timestamp": str(message.timestamp),
        },
    )


def _refuse(reason: str) -> ProviderResult:
    return ProviderResult(success=False, error=reason, metadata={"retryable": False})


def _buttons(content: RichContent) -> list[tuple[str, str, str]]:
    """Read RoomKit quick replies, Telegram-style links and postbacks."""
    buttons: list[tuple[str, str, str]] = []
    for button in content.buttons:
        label = button.get("text", button.get("label"))
        if "url" in button:
            if (
                button.get("type", "url") != "url"
                or {"callback_data", "payload", "id"} & button.keys()
            ):
                raise ValueError("Ambiguous link button")
            kind, data = "url", button["url"]
        elif button.get("type", "postback") == "postback":
            kind = "reply"
            data = button.get("callback_data", button.get("payload", button.get("id")))
        else:
            raise ValueError("Unsupported button")
        if not isinstance(label, str) or not isinstance(data, str):
            raise ValueError("Missing button label or action")
        buttons.append((label, kind, data))
    buttons.extend((text, "reply", text) for text in content.quick_replies)
    return buttons


async def _await_send(
    pending: PendingText, stopped: Callable[[], bool] | None = None, *, deadline: float = 35
) -> ProviderResult:
    try:
        async with asyncio.timeout(deadline):
            while (outcome := pending.poll()) is None:  # noqa: ASYNC110 - native worker
                if stopped is not None and stopped():
                    return _refuse("whatsapp_unconfirmed")
                await asyncio.sleep(0.02)
    except TimeoutError:
        return _refuse("whatsapp_unconfirmed")
    finally:
        pending.cancel()
    status, message_id = outcome
    if not message_id or status not in ("acknowledged", "acknowledged_partial"):
        return _refuse(f"whatsapp_{status}")
    return ProviderResult(
        success=True,
        provider_message_id=message_id,
        metadata={"sent_message_ids": [message_id], "status": status},
    )


class WhatsAppPersonalSourceProvider(BaseSourceProvider):
    """Receive private texts and, when enabled, group texts on a linked account.

    Pending deliveries are included by default. With `live_only=True`, the
    native inbox ignores texts WhatsApp marks as offline on every connection.
    Set `self_chat=True` to also receive notes sent to yourself from another
    device. With groups enabled, set `own_group_messages=True` to receive group
    texts from other devices on the linked account. Both use `is_from_me=True`.
    Check `is_group` before routing private notes. With `groups=True`, opt in
    to `group_media=True` for live photo captions and voice note events.
    Set `private_media=True` independently for incoming one-to-one attachments.
    Authorize the sender and request before calling `download_private_media`
    or `download_group_media`.
    """

    def __init__(
        self,
        device: WhatsAppDevice,
        channel_id: str = "whatsapp-personal",
        *,
        groups: bool = False,
        live_only: bool = False,
        self_chat: bool = False,
        own_group_messages: bool = False,
        group_media: bool = False,
        private_media: bool = False,
    ) -> None:
        super().__init__()
        self.channel_id = channel_id
        self._device = device
        self._groups = groups
        self._live_only = live_only
        self._self_chat = self_chat
        self._own_group_messages = own_group_messages
        self._group_media = groups and group_media
        self._private_media = private_media
        self._last_typing_route: str | None = None
        self._session: Session | None = None
        self._listener: asyncio.Task[None] | None = None
        self._closed = asyncio.Event()
        self._closed.set()

    @property
    def name(self) -> str:
        return f"whatsapp-personal:{self.channel_id}"

    async def start(self, emit: EmitCallback) -> None:
        """Run until stopped. Joining a source never creates or replaces a link."""
        if not self._closed.is_set():
            raise RuntimeError("WhatsApp source already running")
        self._closed.clear()
        self._reset_stop()
        self._set_status(SourceStatus.CONNECTING)
        try:
            self._session = self._device._start_text(
                groups=self._groups,
                live_only=self._live_only,
                self_chat=self._self_chat,
                own_group_messages=self._own_group_messages,
                group_media=self._group_media,
                private_media=self._private_media,
            )
            self._listener = asyncio.create_task(self._listen(self._session, emit))
            await self._listener
        except asyncio.CancelledError:
            if not self._should_stop():
                raise
        except Exception:
            # An exception from the SDK, storage or the host's emit callback
            # can carry private data. Keep it out of RoomKit lifecycle logs.
            failure = self._session.failure if self._session else None
            error = f"WhatsApp text source failed ({failure or 'unavailable'})"
            self._set_status(SourceStatus.ERROR, error)
            raise RuntimeError(error) from None
        finally:
            self._listener = None
            session, self._session = self._session, None
            try:
                if session is not None:
                    session.close()
                    try:
                        async with asyncio.timeout(20):
                            while not session.finished:  # noqa: ASYNC110 - native worker
                                await asyncio.sleep(0.02)
                    finally:
                        self._device._release_text(session)
            finally:
                if self.status != SourceStatus.ERROR:
                    self._set_status(SourceStatus.STOPPED)
                self._closed.set()

    async def _listen(self, session: Session, emit: EmitCallback) -> None:
        while not self._should_stop():
            state = session.state
            if state == "ready":
                if self.status != SourceStatus.CONNECTED:
                    self._set_status(SourceStatus.CONNECTED)
                if message := session.read_text():
                    await emit(_inbound(self.channel_id, message))
                    self._record_message()
                    continue
            elif state == "reconnecting":
                if self.status != SourceStatus.RECONNECTING:
                    self._set_status(SourceStatus.RECONNECTING)
            elif state != "connecting":
                raise RuntimeError("WhatsApp session ended")
            await asyncio.sleep(0.05)

    async def stop(self) -> None:
        """Stop receiving, cancel pending work and let the SDK flush the link."""
        self._stop_event.set()
        if self._listener is asyncio.current_task():
            return
        if self._listener is not None:
            self._listener.cancel()
        await self._closed.wait()
        self._set_status(SourceStatus.STOPPED)

    async def send_text(self, to: str, body: str) -> ProviderResult:
        """Submit one text and wait for WhatsApp's matching server acknowledgement."""
        if not body.strip():
            return _refuse("empty_message")
        session = self._session
        if session is None or self.status != SourceStatus.CONNECTED or self._should_stop():
            return _refuse("whatsapp_disconnected")
        try:
            pending = session.send_text(to, body)
        except ValueError:
            return _refuse("invalid_recipient")
        except RuntimeError:
            return _refuse("whatsapp_unavailable")
        return await _await_send(
            pending, lambda: self._session is not session or self._should_stop()
        )

    async def send_voice_note(
        self, to: str, pcm: bytes, *, sample_rate: int = 24000
    ) -> ProviderResult:
        """Encode mono PCM16LE as a private WhatsApp voice note, up to two minutes."""
        if (
            to.endswith("@g.us")
            or not isinstance(pcm, bytes)
            or not isinstance(sample_rate, int)
            or sample_rate not in (8000, 12000, 16000, 24000, 48000)
            or not 0 < len(pcm) <= 240 * sample_rate
            or len(pcm) % 2
        ):
            return _refuse("invalid_content")
        return await self._action(
            lambda session: session.send_voice_note(to, pcm, sample_rate),
            self_only=False,
            deadline=60,
        )

    def _group_target(self, message: InboundMessage) -> tuple[str, str, str] | None:
        metadata = message.metadata
        group = metadata.get("group_jid")
        sender = metadata.get("raw_jid")
        mid = message.provider_message_id
        if (
            not self._groups
            or message.channel_id != self.channel_id
            or metadata.get("is_group") is not True
            or (
                metadata.get("is_from_me") is not False
                and not (
                    self._own_group_messages
                    and metadata.get("is_from_me") is True
                    and message.sender_id == f"+{self._device.account}"
                )
            )
            or not isinstance(group, str)
            or not group
            or group != metadata.get("chat_jid")
            or not isinstance(sender, str)
            or not sender
            or not mid
            or not isinstance(message.content, TextContent)
        ):
            return None
        return group, sender, mid

    async def download_group_media(self, message: InboundMessage) -> bytes:
        """Fetch a recent, live group photo (JPEG) or voice note (16 kHz mono PCM16LE).

        Authorize the group, participant and request before calling. The linked
        session holds the encrypted reference. No key or URL is in the message.
        """
        target = self._group_target(message)
        if not self._group_media or target is None or "private_media" in message.metadata:
            raise ValueError("Unavailable WhatsApp group attachment")
        return await self._download(message, target, private=False)

    def _private_target(self, message: InboundMessage) -> tuple[str, str, str] | None:
        metadata = message.metadata
        chat, sender = metadata.get("chat_jid"), metadata.get("raw_jid")
        mid = message.provider_message_id
        if (
            message.channel_id != self.channel_id
            or metadata.get("is_offline") is not False
            or any(key in metadata for key in ("poll_id", "button_message_id", "callback_data"))
            or metadata.get("is_group") is not False
            or metadata.get("is_from_me") is not False
            or metadata.get("group_jid") != ""
            or "group_media" in metadata
            or not isinstance(chat, str)
            or not chat.endswith(("@lid", "@s.whatsapp.net"))
            or not isinstance(sender, str)
            or not sender.endswith(("@lid", "@s.whatsapp.net"))
            or not mid
            or not isinstance(message.content, TextContent)
        ):
            return None
        return chat, sender, mid

    async def react_to_private(self, message: InboundMessage, emoji: str) -> ProviderResult:
        """React to a recent incoming private message. An empty emoji removes it."""
        target = self._private_target(message)
        if target is None:
            return _refuse("invalid_quote")
        return await self._action(
            lambda session: session.react_to_private(*target, emoji), self_only=False
        )

    async def download_private_media(self, message: InboundMessage) -> bytes:
        """Fetch an authorized incoming private JPEG or voice note (16 kHz mono PCM16LE)."""
        target = self._private_target(message)
        if not self._private_media or target is None:
            raise ValueError("Unavailable WhatsApp private attachment")
        return await self._download(message, target, private=True)

    async def _download(
        self, message: InboundMessage, target: tuple[str, str, str], *, private: bool
    ) -> bytes:
        session = self._session
        kind = message.metadata.get("private_media" if private else "group_media")
        if (
            not isinstance(kind, str)
            or kind not in ("photo", "voice")
            or message.metadata.get("is_offline") is not False
            or session is None
            or self.status != SourceStatus.CONNECTED
            or self._should_stop()
        ):
            raise ValueError("Unavailable WhatsApp attachment")
        account = self._device._linked_account()
        download = session.download_private_media if private else session.download_group_media
        pending = download(*target, kind)
        try:
            async with asyncio.timeout(35):
                while self._session is session and not self._should_stop():
                    data = pending.poll()
                    if data is not None:
                        if data and self._device._linked_account() == account:
                            return data
                        break
                    await asyncio.sleep(0.02)
            raise RuntimeError("WhatsApp media unavailable")
        finally:
            pending.cancel()

    async def react_to_group(self, message: InboundMessage, emoji: str) -> ProviderResult:
        """React to a recent group text. An empty emoji removes the reaction."""
        target = self._group_target(message)
        if target is None:
            return _refuse("invalid_quote")
        return await self._action(
            lambda session: session.react_to_group(*target, emoji), self_only=False
        )

    async def reply_text(self, message: InboundMessage, body: str) -> ProviderResult:
        """Quote a recently received group text in its original group."""
        target = self._group_target(message)
        if target is None:
            return _refuse("invalid_quote")
        if not body.strip():
            return _refuse("empty_message")
        return await self._action(
            lambda session: session.reply_text(*target, body), self_only=False
        )

    async def send_rich(self, to: str, content: RichContent) -> ProviderResult:
        """Send RoomKit text with up to three native reply or link buttons in a direct chat."""
        body = content.plain_text or content.body
        if not content.buttons and not content.quick_replies:
            return await self.send_text(to, body)
        try:
            buttons = _buttons(content)
        except ValueError:
            return _refuse("unsupported_button")
        return await self._action(
            lambda session: session.send_buttons(to, body, buttons), self_only=False
        )

    @property
    def last_typing_route(self) -> str | None:
        """Address family used by the latest typing update, without the recipient ID."""
        return self._last_typing_route

    async def send_typing(self, to: str, *, is_typing: bool = True) -> str:
        """Return a local status. Only a completed transport write yields `sent`."""
        return await self._chat_state(to, is_typing, recording=False)

    async def send_recording(self, to: str, *, is_recording: bool = True) -> str:
        """Show or clear the voice recording indicator in a private chat."""
        if to.endswith("@g.us"):
            return "unavailable"
        return await self._chat_state(to, is_recording, recording=True)

    async def _chat_state(self, to: str, active: bool, *, recording: bool) -> str:
        self._last_typing_route = None
        session = self._session
        if session is None or self.status != SourceStatus.CONNECTED:
            return "unavailable"
        # A cancelled reply can still clear its indicator before the source closes.
        if active and self._should_stop():
            return "stopping"
        try:
            pending = (
                session.send_recording(to, active) if recording else session.send_typing(to, active)
            )
            try:
                async with asyncio.timeout(0.6):
                    while (outcome := pending.poll()) is None:  # noqa: ASYNC110 - native worker
                        await asyncio.sleep(0.01)
                    route = pending.typing_route
                    if route in ("pn", "lid", "group"):
                        self._last_typing_route = route
                    return outcome[0]
            finally:
                pending.cancel()
        except TimeoutError:
            return "timeout"
        except (RuntimeError, ValueError):
            return "unavailable"

    async def send_self_poll(self, question: str, choices: list[str]) -> ProviderResult:
        """Ask one question in Message yourself. Only the latest question accepts a vote."""
        return await self._action(lambda session: session.send_self_poll(question, choices))

    async def react_to_self(self, message_id: str, emoji: str) -> ProviderResult:
        """React to a note in Message yourself. An empty emoji removes a reaction."""
        return await self._action(lambda session: session.react_to_self(message_id, emoji))

    async def _action(
        self,
        submit: Callable[[Session], PendingText],
        *,
        self_only: bool = True,
        deadline: float = 35,
    ) -> ProviderResult:
        session = self._session
        if (
            (self_only and not self._self_chat)
            or session is None
            or self.status != SourceStatus.CONNECTED
            or self._should_stop()
        ):
            return _refuse("whatsapp_unavailable")
        try:
            if session.account != self._device._linked_account():
                return _refuse("whatsapp_unavailable")
            pending = submit(session)
        except ValueError:
            return _refuse("invalid_content")
        except (RuntimeError, OSError):
            return _refuse("whatsapp_unavailable")
        return await _await_send(
            pending, lambda: self._session is not session or self._should_stop(), deadline=deadline
        )


class WhatsAppPersonalProvider(WhatsAppProvider):
    """Outbound RoomKit provider. The paired source owns the connection."""

    def __init__(self, source: WhatsAppPersonalSourceProvider) -> None:
        self._source = source

    @property
    def name(self) -> str:
        return "whatsapp-personal"

    async def send_typing(self, to: str, *, is_typing: bool = True) -> None:
        """Advertise text activity for this chat only."""
        await self._source.send_typing(to, is_typing=is_typing)

    def channel(self, *, default_country_code: str | None = None) -> TransportChannel:
        """Use RoomKit's WhatsApp Personal routing for texts and reply buttons."""
        return TransportChannel(
            self._source.channel_id,
            ChannelType.WHATSAPP_PERSONAL,
            provider=self,
            capabilities=ChannelCapabilities(
                media_types=[ChannelMediaType.TEXT, ChannelMediaType.RICH],
                max_length=4096,
                supports_typing=True,
                supports_buttons=True,
                max_buttons=3,
                supports_quick_replies=True,
            ),
            country_code=default_country_code,
        )

    async def send(self, event: RoomEvent, to: str) -> ProviderResult:
        content = event.content
        if isinstance(content, RichContent):
            return await self._source.send_rich(to, content)
        if isinstance(content, TextContent):
            return await self._source.send_text(to, content.body)
        return _refuse("unsupported_content")
