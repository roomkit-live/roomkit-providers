"""A RoomKit Teams provider over any Teams provider of the contract (RFC
Appendix A.6), and the makers of a vendor's readers of an activity.

The provider keeps the conversations it can send to in a
``ConversationReferenceStore``, here in Python: the host's own, or an
in-memory one. What reaches the vendor is the native provider's, asked
without a store: the reference of an activity, a send to a reference, a
conversation started with its reference, the roster of an activity. A send
comes back as RoomKit's ``ProviderResult``, how long its request took
written on the telemetry RoomKit's channel hands the provider
(``roomkit.delivery.send_ms``); what Python's provider raises is raised.
"""

from __future__ import annotations

import json
from collections.abc import Callable
from contextlib import suppress
from copy import deepcopy
from typing import Any, ClassVar

from pydantic import BaseModel
from roomkit.models import (
    DeleteContent,
    EditContent,
    InboundMessage,
    ProviderResult,
    RoomEvent,
    TextContent,
)
from roomkit.providers.teams import TeamsProvider as RoomKitTeamsProvider
from roomkit.telemetry import NoopTelemetryProvider

from .. import _native, _process
from .._delivery_event import delivery_event
from .._event_text import extract_event_text
from ..llm._failure import failing_as_roomkit
from ._config import Config, Veiled
from ._conversation_store import ConversationReferenceStore, InMemoryConversationReferenceStore
from ._models import TeamsMember


class Provider[C: BaseModel](RoomKitTeamsProvider):
    """A RoomKit Teams provider over a Teams provider the native module
    holds.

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
                raise TypeError("a Teams provider's class names its configuration (config=...)")
            return
        cls._configured_by = config

    def __init__(
        self,
        config: C,
        *,
        conversation_store: ConversationReferenceStore | None = None,
    ) -> None:
        """Build the provider of ``config``, the provider's own configuration
        or RoomKit's of the same provider, keeping its conversations in
        ``conversation_store``, an in-memory store unless given. The
        configuration is read once, here."""
        # From here on no frame holds the configuration as it shows itself.
        veiled = Veiled(config, type(self)._configured_by)
        if not veiled.taken():
            raise TypeError(
                "config must be the provider's own configuration, or RoomKit's of the same "
                "provider: one derived from either belongs to another provider"
            )
        _process.enter()
        with failing_as_roomkit():
            native = veiled.native_teams()
        self._config = veiled.held()
        self._native = native
        self._name = native.name
        self._changes_by_provider_message_id = native.changes_by_provider_message_id
        self._conversation_store: ConversationReferenceStore | None = (
            conversation_store
            if conversation_store is not None
            else InMemoryConversationReferenceStore()
        )

    @property
    def name(self) -> str:
        """The name RoomKit records the provider under: its own class's in
        RoomKit, which it takes the place of."""
        return self._name

    @property
    def changes_by_provider_message_id(self) -> bool:
        """Whether ``send`` edits and deletes an activity it sent by the ids
        Teams gave it, as the native provider says (RFC §6.6): read once,
        when it is built."""
        return self._changes_by_provider_message_id

    @property
    def conversation_store(self) -> ConversationReferenceStore:
        """The conversation reference store."""
        if self._conversation_store is None:
            raise RuntimeError(f"{self._name} has been closed")
        return self._conversation_store

    def _open(self) -> None:
        """Refuse a call once the provider is closed, as RoomKit's does."""
        if self._conversation_store is None:
            raise RuntimeError(f"{self._name} has been closed")
        _process.start()

    async def save_conversation_reference(self, activity_dict: dict[str, Any]) -> None:
        """Keep the reference of the conversation an activity the bot
        received came from, under its id, as RoomKit's provider of the vendor
        keeps it."""
        _process.start()
        vendor = type(self)._configured_by._vendor  # type: ignore[attr-defined]
        kept = _native.teams_reference_of(vendor, json.dumps(activity_dict))
        if kept is not None:
            conversation_id, reference = kept
            await self.conversation_store.save(conversation_id, json.loads(reference))

    async def send(self, event: RoomEvent, to: str) -> ProviderResult:
        """Send ``event`` to the Teams conversation ``to``, whose reference
        the store keeps, as RoomKit's provider of the vendor sends it; an
        edit or a delete changes the activities it names. An event with no
        text, a change the provider cannot make, or a conversation the store
        does not keep, is refused, final (``retryable`` false), as RoomKit's
        provider refuses it."""
        refused = _refused(event)
        if refused is not None:
            return ProviderResult(success=False, error=refused, metadata={"retryable": False})
        reference = await self.conversation_store.get(to)
        if reference is None:
            return ProviderResult(
                success=False,
                error="no_conversation_reference",
                metadata={"conversation_id": to, "retryable": False},
            )
        content = event.content
        if not isinstance(content, EditContent | DeleteContent):
            content = TextContent(body=extract_event_text(event))
        sent = delivery_event(event, content, threaded=True)
        _process.start()
        with failing_as_roomkit():
            given, send_ms = await self._native.send_to_reference(
                json.dumps(reference), sent.model_dump_json()
            )
        for measured in send_ms:
            self._measured(measured)
        return ProviderResult.model_validate_json(given)

    async def create_personal_conversation(
        self,
        service_url: str,
        user_id: str,
        *,
        tenant_id: str | None = None,
    ) -> str:
        """Start a 1:1 conversation with the user ``user_id``, keep its
        reference, and give its id: what ``send`` takes as ``to``."""
        self._open()
        given = await self._native.create_personal(service_url, user_id, tenant_id)
        return await self._kept(given)

    async def create_channel_conversation(
        self,
        service_url: str,
        channel_id: str,
        *,
        tenant_id: str | None = None,
    ) -> str:
        """Start a conversation in the Teams channel ``channel_id``, keep its
        reference, and give its id: what ``send`` takes as ``to``."""
        self._open()
        given = await self._native.create_channel(service_url, channel_id, tenant_id)
        return await self._kept(given)

    async def _kept(self, given: tuple[str, str] | BaseException) -> str:
        """The conversation a creation started, its reference kept; what it
        raised in its place, raised."""
        if isinstance(given, BaseException):
            raise given
        conversation_id, reference = given
        await self.conversation_store.save(conversation_id, json.loads(reference))
        return conversation_id

    async def get_member(self, activity: dict[str, Any], member_id: str) -> TeamsMember | None:
        """The member ``member_id`` of the conversation ``activity`` came
        from; None when the roster has none or the call fails."""
        self._open()
        given = await self._native.get_member(json.dumps(activity), member_id)
        if isinstance(given, BaseException):
            raise given
        return None if given is None else TeamsMember(**json.loads(given))

    async def list_members(
        self,
        activity: dict[str, Any],
        *,
        max_count: int | None = None,
    ) -> list[TeamsMember]:
        """The members of the conversation ``activity`` came from, page by
        page, ``max_count`` at most; when a page fails, those read before
        it."""
        self._open()
        given = await self._native.list_members(json.dumps(activity), max_count)
        if isinstance(given, BaseException):
            raise given
        return [TeamsMember(**member) for member in json.loads(given)]

    def verify_signature(self, payload: bytes, signature: str) -> bool:
        """Whether ``signature``, the request's ``Authorization`` header,
        authenticates ``payload``, the request's body, as RoomKit's provider
        of the vendor decides it. It may fetch what it checks against, and
        blocks while it does: an asynchronous caller runs it in a thread
        (``asyncio.to_thread``)."""
        _process.start()
        return self._native.verify_signature(payload, signature)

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
        """Release what the provider holds: its store is let go. It never
        raises: where nothing can be released any more, in a forked child or
        once the interpreter is exiting, it does nothing."""
        self._conversation_store = None
        if _process.forked():
            return
        _process.start()
        with suppress(RuntimeError):
            await self._native.close()


def webhook_reader(vendor: str) -> Callable[[dict[str, Any], str], list[InboundMessage]]:
    """The vendor's ``parse_teams_webhook(payload, channel_id)``: the
    messages an activity brings, received on ``channel_id``."""

    def parse(payload: dict[str, Any], channel_id: str) -> list[InboundMessage]:
        """The messages an activity of the vendor brings, received on
        ``channel_id``, as RoomKit's function of the same name reads them.
        Check the request's token first: the endpoint is public."""
        _process.start()
        read = _native.teams_webhook(vendor, json.dumps(payload), channel_id)
        messages = json.loads(read)
        for message in messages:
            # An activity maps to one envelope. Its audit copy must keep
            # attachment fields that exceed the native JSON integer range.
            message["raw_payload"] = deepcopy(payload)
        return [InboundMessage.model_validate(message) for message in messages]

    return parse


def activity_reader(vendor: str) -> Callable[[dict[str, Any]], dict[str, Any]]:
    """The vendor's ``parse_teams_activity(payload)``."""

    def parse(payload: dict[str, Any]) -> dict[str, Any]:
        """What an activity brings, as RoomKit's function of the same name
        reads it."""
        _process.start()
        fields: dict[str, Any] = json.loads(_native.teams_activity(vendor, json.dumps(payload)))
        return fields

    return parse


def bot_added_reader(vendor: str) -> Callable[..., bool]:
    """The vendor's ``is_bot_added(payload, bot_id=None)``."""

    def added(payload: dict[str, Any], bot_id: str | None = None) -> bool:
        """Whether a ``conversationUpdate`` adds the bot, as RoomKit's
        function of the same name decides it."""
        _process.start()
        return _native.teams_bot_added(vendor, json.dumps(payload), bot_id)

    return added


def reactions_reader(vendor: str) -> Callable[[dict[str, Any]], list[dict[str, Any]]]:
    """The vendor's ``parse_teams_reactions(payload)``."""

    def parse(payload: dict[str, Any]) -> list[dict[str, Any]]:
        """The reactions an activity adds or removes, as RoomKit's function
        of the same name reads them."""
        _process.start()
        read: list[dict[str, Any]] = json.loads(
            _native.teams_reactions(vendor, json.dumps(payload))
        )
        return read

    return parse


def _refused(event: RoomEvent) -> str | None:
    """What RoomKit's provider of the vendor refuses ``event`` with before
    it reads the store: a change it cannot make, an edit naming no activity
    or several or to anything but a text, a delete naming none
    (``unsupported_change``); a message with no text (``empty_message``)."""
    content = event.content
    if isinstance(content, DeleteContent):
        return None if content.target_provider_message_ids else "unsupported_change"
    if isinstance(content, EditContent):
        ids = content.target_provider_message_ids or []
        edits_one_text = len(ids) == 1 and isinstance(content.new_content, TextContent)
        return None if edits_one_text else "unsupported_change"
    return None if extract_event_text(event) else "empty_message"
