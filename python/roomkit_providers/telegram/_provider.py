"""A RoomKit Telegram provider over any Telegram provider of the contract
(RFC Appendix A.13), and the reader of a vendor's webhook.

What RoomKit asks of a Telegram provider is translated here, once, for
every Telegram provider the native module holds: the event crosses as JSON
with the recipient; the result comes back as RoomKit's ``ProviderResult``,
a refusal among them; an error the provider raised in place of a result as
RoomKit's ``ProviderError``. How long the provider's request took, when it
measured one, is written on the telemetry RoomKit's channel hands the
provider (``roomkit.delivery.send_ms``), as RoomKit's own providers write
it. A signature check raises what RoomKit's provider of the vendor raises.

A vendor's Python provider takes its configuration alone; its webhook
reader is a module function made here (``webhook_reader``), which gives the
list of messages a webhook brings.
"""

from __future__ import annotations

import json
import logging
from collections.abc import Callable
from contextlib import suppress
from copy import deepcopy
from dataclasses import dataclass
from typing import Any, ClassVar, Self

from pydantic import BaseModel, TypeAdapter
from roomkit.models import (
    CompositeContent,
    EditContent,
    EventContent,
    InboundMessage,
    LocationContent,
    MediaContent,
    ProviderResult,
    RichContent,
    RoomEvent,
    SystemContent,
    TemplateContent,
    TextContent,
    ToolCallContent,
)
from roomkit.providers.telegram import TelegramProvider as RoomKitTelegramProvider
from roomkit.telemetry import NoopTelemetryProvider

from .. import _native, _process
from .._delivery_event import delivery_event
from ..llm._failure import failing_as_roomkit
from ._config import Config, Veiled

logger = logging.getLogger("roomkit_providers.telegram")


def _content(content: EventContent) -> EventContent:
    """Keep Telegram's native parts, excluding application-only objects."""
    match content:
        case CompositeContent(parts=parts):
            return CompositeContent(parts=[_content(part) for part in parts])
        case MediaContent():
            return content.model_copy(update={"size_bytes": None})
        case RichContent():
            keys = ("text", "callback_data", "url")
            buttons = [{k: b[k] for k in keys if k in b} for b in content.buttons]
            return content.model_copy(update={"buttons": buttons, "cards": []})
        case SystemContent() | TemplateContent():
            return TextContent(body=content.body or "")
        case ToolCallContent():
            return TextContent(body="")
        case _:
            return content


class Provider[C: BaseModel](RoomKitTelegramProvider):
    """A RoomKit Telegram provider over a Telegram provider the native
    module holds.

    Its name comes from the native provider, read once, when it is built. A
    vendor's class is one statement, which names its configuration::

        class Vendor(Provider[VendorConfig | RoomKitVendorConfig], config=VendorConfig):
            ...
    """

    _configured_by: ClassVar[type[Config]]
    """The provider's configuration, which names its vendor."""

    def __init_subclass__(cls, *, config: type[Config] | None = None, **kwargs: Any) -> None:
        super().__init_subclass__(**kwargs)
        if config is None:
            if not hasattr(cls, "_configured_by"):
                raise TypeError("a Telegram provider's class names its configuration (config=...)")
            return
        cls._configured_by = config

    def __init__(self, config: C) -> None:
        """Build the provider of ``config``, the provider's own configuration
        or RoomKit's of the same provider. The configuration is read once,
        here."""
        # From here on no frame holds the configuration as it shows itself.
        veiled = Veiled(config, type(self)._configured_by)
        if not veiled.taken():
            raise TypeError(
                "config must be the provider's own configuration, or RoomKit's of the same "
                "provider: one derived from either belongs to another provider"
            )
        _process.enter()
        with failing_as_roomkit():
            native = veiled.native_telegram()
        self._config = veiled.held()
        self._hold(native)

    @classmethod
    def _over(cls, native: _native._TelegramProvider) -> Self:
        """A provider over a native provider already built: for the tests of
        the crossing, which script one."""
        provider = cls.__new__(cls)
        provider._hold(native)
        return provider

    def _hold(self, native: _native._TelegramProvider) -> None:
        """Hold `native`, the name it gives itself, and whether it changes a
        message by Telegram's ids."""
        self._closed = False
        self._native = native
        self._name = native.name
        self._changes_by_provider_message_id = native.changes_by_provider_message_id

    @property
    def name(self) -> str:
        """The name RoomKit records the provider under: its own class's in
        RoomKit, which it takes the place of."""
        return self._name

    @property
    def changes_by_provider_message_id(self) -> bool:
        """Whether ``send`` edits and deletes a message it sent by the ids
        Telegram gave it, as the native provider says (RFC §6.6): read
        once, when it is built."""
        return self._changes_by_provider_message_id

    def _open(self) -> None:
        if self._closed:
            raise RuntimeError("Cannot send a request, as the client has been closed.")

    async def send(self, event: RoomEvent, to: str) -> ProviderResult:
        """Send ``event`` to the Telegram chat ``to``: what the vendor makes
        of that is its own, as RoomKit's provider of the vendor makes it."""
        self._open()
        content = event.content
        if isinstance(content, EditContent) and not isinstance(content.new_content, TextContent):
            return ProviderResult(
                success=False, error="unsupported_change", metadata={"retryable": False}
            )
        sent = delivery_event(event, _content(content))
        _process.start()
        with failing_as_roomkit():
            given, send_ms = await self._native.send(sent.model_dump_json(), to)
            # A provider may measure its request and fail after it: the
            # measure is written first, as RoomKit's own providers write it.
            for measured in send_ms:
                self._measured(measured)
            if isinstance(given, BaseException):
                raise given
        return ProviderResult.model_validate_json(given)

    def verify_signature(self, payload: bytes, signature: str) -> bool:
        """Whether ``signature`` signs ``payload``, as the vendor checks it;
        what it raises is what RoomKit's provider of the vendor raises."""
        _process.start()
        return self._native.verify_signature(payload, signature)

    async def _api(self, method: str, **arguments: Any) -> Any:
        """The vendor's method ``method``, called with ``arguments``: what
        it gave, as JSON. How long its request took is written as a send's
        is; what it raised is RoomKit's error."""
        self._open()
        _process.start()
        with failing_as_roomkit():
            given, send_ms = await self._native.api_call(method, json.dumps(arguments))
            for measured in send_ms:
                self._measured(measured)
            if isinstance(given, BaseException):
                raise given
        return json.loads(given)

    async def get_me(self) -> ProviderResult:
        """Identify the account behind the token (``getMe``)."""
        return ProviderResult.model_validate(await self._api("get_me"))

    async def get_updates(self, *, limit: int = 100, offset: int | None = None) -> ProviderResult:
        """Pull pending updates (``getUpdates``)."""
        answer = await self._api("get_updates", limit=limit, offset=offset)
        return ProviderResult.model_validate(answer)

    async def set_webhook(
        self,
        url: str,
        *,
        secret: str | None = None,
        allowed_updates: list[str] | None = None,
        drop_pending_updates: bool = False,
    ) -> ProviderResult:
        """Register the URL updates are posted to (``setWebhook``). A secret
        the platform accepted becomes the one ``verify_signature`` checks."""
        answer = await self._api(
            "set_webhook",
            url=url,
            secret=secret,
            allowed_updates=allowed_updates,
            drop_pending_updates=drop_pending_updates,
        )
        return ProviderResult.model_validate(answer)

    async def delete_webhook(self, *, drop_pending_updates: bool = False) -> ProviderResult:
        """Stop updates being posted (``deleteWebhook``)."""
        answer = await self._api("delete_webhook", drop_pending_updates=drop_pending_updates)
        return ProviderResult.model_validate(answer)

    async def leave_chat(self, chat_id: str) -> ProviderResult:
        """Leave a group, a supergroup or a channel (``leaveChat``)."""
        return ProviderResult.model_validate(await self._api("leave_chat", chat_id=chat_id))

    async def send_message(self, chat_id: str, text: str) -> ProviderResult:
        """Send text as it stands, no Markdown rendered (``sendMessage``)."""
        answer = await self._api("send_message", chat_id=chat_id, text=text)
        return ProviderResult.model_validate(answer)

    async def send_force_reply(self, chat_id: str, text: str) -> ProviderResult:
        """Send a message a reply box opens under."""
        answer = await self._api("send_force_reply", chat_id=chat_id, text=text)
        return ProviderResult.model_validate(answer)

    async def send_chat_action(self, chat_id: str, action: str = "typing") -> ProviderResult:
        """Show a transient status such as typing (``sendChatAction``)."""
        answer = await self._api("send_chat_action", chat_id=chat_id, action=action)
        return ProviderResult.model_validate(answer)

    async def answer_callback_query(self, callback_query_id: str, text: str = "") -> ProviderResult:
        """Acknowledge an inline-button press (``answerCallbackQuery``)."""
        answer = await self._api(
            "answer_callback_query", callback_query_id=callback_query_id, text=text
        )
        return ProviderResult.model_validate(answer)

    async def edit_message_text(
        self,
        chat_id: str,
        message_id: int | str,
        text: str,
        *,
        reply_markup: dict[str, Any] | None = None,
    ) -> ProviderResult:
        """Rewrite a message already in the chat (``editMessageText``)."""
        answer = await self._api(
            "edit_message_text",
            chat_id=chat_id,
            message_id=message_id,
            text=text,
            reply_markup=reply_markup,
        )
        return ProviderResult.model_validate(answer)

    async def edit_message_reply_markup(
        self, chat_id: str, message_id: int | str, reply_markup: dict[str, Any]
    ) -> ProviderResult:
        """Replace a message's keyboard and nothing else
        (``editMessageReplyMarkup``)."""
        answer = await self._api(
            "edit_message_reply_markup",
            chat_id=chat_id,
            message_id=message_id,
            reply_markup=reply_markup,
        )
        return ProviderResult.model_validate(answer)

    async def get_file(self, file_id: str) -> str | None:
        """Resolve an inbound ``file_id`` to a file path, or None where the
        platform refused the file or the call failed."""
        found = await self._api("get_file", file_id=file_id)
        if isinstance(found, str):
            return found
        logger.warning("Telegram getFile failed")
        return None

    async def download_file(self, file_path: str) -> bytes | None:
        """The bytes behind a path ``get_file`` gave, or None where the
        download failed."""
        self._open()
        _process.start()
        data = await self._native.download_file(file_path)
        if data is None:
            logger.warning("Telegram file download failed")
        return data

    def _measured(self, send_ms: float) -> None:
        """Writes how long the provider's request took on the telemetry
        RoomKit's channel handed the provider."""
        telemetry = getattr(self, "_telemetry", None) or NoopTelemetryProvider()
        telemetry.record_metric(
            "roomkit.delivery.send_ms",
            send_ms,
            unit="ms",
            attributes={"provider": self._name},
        )

    async def close(self) -> None:
        """Release what the provider holds. It never raises: where nothing
        can be released any more, in a forked child or once the interpreter
        is exiting, it does nothing."""
        if self._closed or _process.forked():
            return
        self._closed = True
        _process.start()
        with suppress(RuntimeError):
            await self._native.close()


class Api:
    """The platform's API alone: a vendor's provider without its send, as
    RoomKit's class of the API is no provider. Built and read as the
    provider is; a vendor's class is one statement::

        class VendorAPI(Api, config=VendorConfig):
            ...
    """

    _configured_by: ClassVar[type[Config]]

    def __init_subclass__(cls, *, config: type[Config] | None = None, **kwargs: Any) -> None:
        super().__init_subclass__(**kwargs)
        if config is not None:
            cls._configured_by = config

    __init__ = Provider.__init__
    _hold = Provider._hold
    _open = Provider._open
    _api = Provider._api
    _measured = Provider._measured
    close = Provider.close
    get_me = Provider.get_me
    get_updates = Provider.get_updates
    set_webhook = Provider.set_webhook
    delete_webhook = Provider.delete_webhook
    leave_chat = Provider.leave_chat
    send_message = Provider.send_message
    send_force_reply = Provider.send_force_reply
    send_chat_action = Provider.send_chat_action
    answer_callback_query = Provider.answer_callback_query
    edit_message_text = Provider.edit_message_text
    edit_message_reply_markup = Provider.edit_message_reply_markup
    get_file = Provider.get_file
    download_file = Provider.download_file


@dataclass(frozen=True)
class TelegramMessageParts:
    """What a ``message`` carries, before anyone decides who sent it:
    RoomKit's ``TelegramMessageParts``."""

    content: TextContent | LocationContent
    metadata: dict[str, Any]
    message_id: str
    sender_id: str
    entities: list[dict[str, Any]]
    reply_to_message_id: str | None
    media_group_id: str | None


@dataclass(frozen=True)
class TelegramCallback:
    """An inline-button press, read but not judged: RoomKit's
    ``TelegramCallback``."""

    id: str
    data: str
    sender_id: str
    chat_id: str
    message_id: int | None
    message_text: str


@dataclass(frozen=True)
class TelegramUpdate:
    """One Update, told apart by the form it took: RoomKit's
    ``TelegramUpdate``. Exactly one of ``message`` and ``callback`` is
    set."""

    message: dict[str, Any] | None
    edited: bool
    callback: TelegramCallback | None


_CONTENT: TypeAdapter[TextContent | LocationContent] = TypeAdapter(TextContent | LocationContent)


def read(vendor: str, function: str, **arguments: Any) -> Any:
    """What the vendor's reader ``function`` gives of ``arguments``, as
    JSON."""
    _process.start()
    with failing_as_roomkit():
        return json.loads(_native.telegram_read(vendor, function, json.dumps(arguments)))


def _message_ids(msg: dict[str, Any]) -> dict[str, Any]:
    """Pass integer identifiers as exact decimal strings where the reader
    projects them to text. This keeps large adjacent message IDs distinct."""
    if not isinstance(msg, dict):
        return msg
    result = msg.copy()
    for field in ("message_id", "media_group_id"):
        if type(msg.get(field)) is int:
            result[field] = str(msg[field])
    for key, field in (("chat", "id"), ("from", "id"), ("reply_to_message", "message_id")):
        nested = msg.get(key)
        if isinstance(nested, dict) and type(nested.get(field)) is int:
            result[key] = {**nested, field: str(nested[field])}
    return result


def _callback(query: dict[str, Any], fields: dict[str, Any]) -> TelegramCallback:
    """A callback retains its message ID as an integer."""
    if not isinstance(query, dict):
        return TelegramCallback(**fields)
    if type(query.get("id")) is int and query["id"]:
        fields["id"] = str(query["id"])
    msg = query.get("message")
    if isinstance(msg, dict):
        if type(msg.get("message_id")) is int:
            fields["message_id"] = msg["message_id"]
        chat = msg.get("chat")
        if isinstance(chat, dict) and type(chat.get("id")) is int:
            fields["chat_id"] = str(chat["id"])
    sender = query.get("from")
    if isinstance(sender, dict) and type(sender.get("id")) is int and sender["id"]:
        fields["sender_id"] = str(sender["id"])
    return TelegramCallback(**fields)


def _original_metadata(msg: dict[str, Any], metadata: dict[str, Any]) -> None:
    """Restore fields the reader passed through the native JSON number range."""
    if "date" in msg:
        metadata["date"] = deepcopy(msg["date"])
    if "media_type" not in metadata:
        return
    media = msg.get(metadata["media_type"])
    if isinstance(media, list) and media:
        media = media[-1]
    if isinstance(media, dict):
        for key in ("duration", "file_size", "file_name", "mime_type"):
            if key in metadata and key in media:
                metadata[key] = deepcopy(media[key])


def message_reader(vendor: str) -> Callable[[dict[str, Any]], TelegramMessageParts | None]:
    """The vendor's ``parse_telegram_message(msg)``."""

    def parse_telegram_message(msg: dict[str, Any]) -> TelegramMessageParts | None:
        """Read a ``message`` object into its parts, attributing nothing:
        RoomKit's function of the same name."""
        parts = read(vendor, "parse_telegram_message", msg=_message_ids(msg))
        if parts is None:
            return None
        _original_metadata(msg, parts["metadata"])
        if parts["entities"]:
            entities = msg.get("entities") or msg["caption_entities"]
            parts["entities"] = [deepcopy(item) for item in entities if isinstance(item, dict)]
        content = _CONTENT.validate_python(parts["content"])
        return TelegramMessageParts(**{**parts, "content": content})

    return parse_telegram_message


def callback_reader(vendor: str) -> Callable[[dict[str, Any]], TelegramCallback]:
    """The vendor's ``parse_telegram_callback(cq)``."""

    def parse_telegram_callback(cq: dict[str, Any]) -> TelegramCallback:
        """Read a ``callback_query`` into its parts: RoomKit's function of the
        same name."""
        return _callback(cq, read(vendor, "parse_telegram_callback", cq=cq))

    return parse_telegram_callback


def update_reader(vendor: str) -> Callable[[dict[str, Any]], TelegramUpdate | None]:
    """The vendor's ``parse_telegram_update(payload)``."""

    def parse_telegram_update(payload: dict[str, Any]) -> TelegramUpdate | None:
        """Read an Update envelope and say which form it took: RoomKit's
        function of the same name."""
        update = read(vendor, "parse_telegram_update", payload=payload)
        if update is None:
            return None
        callback = update["callback"]
        source = "edited_message" if update["edited"] else "message"
        return TelegramUpdate(
            message=deepcopy(payload[source]) if update["message"] is not None else None,
            edited=update["edited"],
            callback=None if callback is None else _callback(payload["callback_query"], callback),
        )

    return parse_telegram_update


def entity_reader(vendor: str) -> Callable[[str, dict[str, Any]], str]:
    """The vendor's ``entity_text(text, entity)``."""

    def entity_text(text: str, entity: dict[str, Any]) -> str:
        """The stretch of ``text`` an entity covers, in UTF-16 code units:
        RoomKit's function of the same name."""
        return read(vendor, "entity_text", text=text, entity=entity)

    return entity_text


def mention_reader(vendor: str) -> Callable[..., bool]:
    """The vendor's ``mentions_bot(msg, *, bot_username=None, bot_id=None)``."""

    def mentions_bot(
        msg: dict[str, Any],
        *,
        bot_username: str | None = None,
        bot_id: int | None = None,
    ) -> bool:
        """Whether a message addresses the account, the fact and not the
        policy: RoomKit's function of the same name."""
        return read(vendor, "mentions_bot", msg=msg, bot_username=bot_username, bot_id=bot_id)

    return mentions_bot


def webhook_reader(
    vendor: str, message_key: str | None = None
) -> Callable[[dict[str, Any], str], list[InboundMessage]]:
    """The vendor's ``parse_telegram_webhook(payload, channel_id)``: the
    messages a webhook brings, received on ``channel_id``."""

    def parse(payload: dict[str, Any], channel_id: str) -> list[InboundMessage]:
        """The messages a Telegram webhook of the vendor brings, received on
        ``channel_id``, as RoomKit's function of the same name reads them.
        Check the webhook's signature first: the endpoint is public, and a
        forged payload reads as well as the vendor's."""
        _process.start()
        if message_key and not isinstance(payload, dict):
            return []
        request = payload
        if message_key and message_key in payload:
            request = {**payload, message_key: _message_ids(payload[message_key])}
        read = _native.telegram_webhook(vendor, json.dumps(request), channel_id)
        messages = json.loads(read)
        if message_key:
            # This webhook contains one update. Other readers can split
            # batches and provide their own per-message audit records.
            for message in messages:
                message["raw_payload"] = deepcopy(payload)
                _original_metadata(payload[message_key], message["metadata"])
        return [InboundMessage.model_validate(message) for message in messages]

    return parse
