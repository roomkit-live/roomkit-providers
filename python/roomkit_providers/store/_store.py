"""Typed adapters for the operations on a native ConversationStore."""

from __future__ import annotations

import logging
from collections.abc import Awaitable
from datetime import datetime
from typing import Any, Protocol

import roomkit.store
from pydantic import TypeAdapter
from pydantic_core import PydanticSerializationError, to_json
from roomkit import Verification, VerificationRequest
from roomkit.models import (
    ChannelBinding,
    EventFilter,
    Identity,
    Observation,
    Participant,
    Room,
    RoomEvent,
    RoomFilter,
    RoomStatus,
    Task,
    ThreadSummary,
    VoiceDeliveryRecord,
)
from roomkit.store import ConversationStore

from ._errors import ERRORS


class NativeStore(Protocol):
    def call(self, method: str, args: str) -> Awaitable[tuple[str, str]]: ...


_CHANNEL_BINDING: TypeAdapter[ChannelBinding] = TypeAdapter(ChannelBinding)
_OPTIONAL_CHANNEL_BINDING: TypeAdapter[ChannelBinding | None] = TypeAdapter(ChannelBinding | None)
_IDENTITY: TypeAdapter[Identity] = TypeAdapter(Identity)
_OPTIONAL_IDENTITY: TypeAdapter[Identity | None] = TypeAdapter(Identity | None)
_NONE: TypeAdapter[None] = TypeAdapter(None)
_OBSERVATION: TypeAdapter[Observation] = TypeAdapter(Observation)
_PARTICIPANT: TypeAdapter[Participant] = TypeAdapter(Participant)
_OPTIONAL_PARTICIPANT: TypeAdapter[Participant | None] = TypeAdapter(Participant | None)
_ROOM: TypeAdapter[Room] = TypeAdapter(Room)
_OPTIONAL_ROOM: TypeAdapter[Room | None] = TypeAdapter(Room | None)
_ROOM_EVENT: TypeAdapter[RoomEvent] = TypeAdapter(RoomEvent)
_OPTIONAL_ROOM_EVENT: TypeAdapter[RoomEvent | None] = TypeAdapter(RoomEvent | None)
_TASK: TypeAdapter[Task] = TypeAdapter(Task)
_OPTIONAL_TASK: TypeAdapter[Task | None] = TypeAdapter(Task | None)
_VERIFICATION: TypeAdapter[Verification] = TypeAdapter(Verification)
_OPTIONAL_VERIFICATION: TypeAdapter[Verification | None] = TypeAdapter(Verification | None)
_VERIFICATION_REQUEST: TypeAdapter[VerificationRequest] = TypeAdapter(VerificationRequest)
_OPTIONAL_VERIFICATION_REQUEST: TypeAdapter[VerificationRequest | None] = TypeAdapter(
    VerificationRequest | None
)
_VOICE_DELIVERY_RECORD: TypeAdapter[VoiceDeliveryRecord] = TypeAdapter(VoiceDeliveryRecord)
_OPTIONAL_VOICE_DELIVERY_RECORD: TypeAdapter[VoiceDeliveryRecord | None] = TypeAdapter(
    VoiceDeliveryRecord | None
)
_BOOL: TypeAdapter[bool] = TypeAdapter(bool)
_STATE: TypeAdapter[dict[str, Any] | None] = TypeAdapter(dict[str, Any] | None)
_SUMMARIES: TypeAdapter[dict[str, ThreadSummary]] = TypeAdapter(dict[str, ThreadSummary])
_MARKERS: TypeAdapter[dict[str, int]] = TypeAdapter(dict[str, int])
_INT: TypeAdapter[int] = TypeAdapter(int)
_CHANNEL_BINDINGS: TypeAdapter[list[ChannelBinding]] = TypeAdapter(list[ChannelBinding])
_OBSERVATIONS: TypeAdapter[list[Observation]] = TypeAdapter(list[Observation])
_PARTICIPANTS: TypeAdapter[list[Participant]] = TypeAdapter(list[Participant])
_ROOM_EVENTS: TypeAdapter[list[RoomEvent]] = TypeAdapter(list[RoomEvent])
_ROOMS: TypeAdapter[list[Room]] = TypeAdapter(list[Room])
_TASKS: TypeAdapter[list[Task]] = TypeAdapter(list[Task])
_VERIFICATIONS: TypeAdapter[list[Verification]] = TypeAdapter(list[Verification])
_ROOM_IDS: TypeAdapter[list[str]] = TypeAdapter(list[str])
_OPTIONAL_STR: TypeAdapter[str | None] = TypeAdapter(str | None)
_CONTEXT: TypeAdapter[tuple[Room | None, list[ChannelBinding], list[Participant]]] = TypeAdapter(
    tuple[Room | None, list[ChannelBinding], list[Participant]]
)


def _record_name(method: str) -> str:
    # Reads and deletes also take text outside a record. Name the record
    # without including the text or the serializer's exception.
    if method.startswith("find_") or method in {"advance_delivered_index", "get_delivered_index"}:
        return "a room"
    if method in {"mark_read", "mark_all_read", "get_unread_count", "list_read_markers"}:
        return "a read marker"
    if method in {"link_address", "unlink_address"}:
        return "an identity"
    for field, name in (
        ("private_state", "a room's private state"),
        ("voice_delivery", "a voice delivery"),
        ("verification_request", "a verification request"),
        ("verification", "a verification"),
        ("identity", "an identity"),
        ("participant", "a participant"),
        ("binding", "a binding"),
        ("task", "a task"),
        ("observation", "an observation"),
        ("room", "a room"),
    ):
        if field in method:
            return name
    return "an event"


def _encode(method: str, args: tuple[object, ...]) -> str:
    try:
        return to_json(args).decode()
    except (PydanticSerializationError, UnicodeError):
        pass
    # Outside the exception handler so even __context__ is safe to inspect.
    record = _record_name(method)
    roomkit.store.written.texts(record, {"arguments": args})
    raise ValueError(f"{record} holds a value the database refuses (serialization)")


def _bounds(limit: int, offset: int = 0) -> None:
    # Check before sending signed Python values to the unsigned Rust API.
    if limit < 0:
        raise ValueError(f"limit must not be negative, got {limit}")
    if offset < 0:
        raise ValueError(f"offset must not be negative, got {offset}")


class Store(ConversationStore):
    """The SDK interface shared by the native storage engines."""

    records_delivery_results_alone = True
    _logger_name = "roomkit.store.sqlite"

    def __init__(self, native: NativeStore) -> None:
        self._native = native

    def _client(self) -> NativeStore:
        return self._native

    async def _call[T](self, method: str, result: TypeAdapter[T], *args: object) -> T:
        kind, value = await self._client().call(method, _encode(method, args))
        if kind == "unreadable_identity":
            logging.getLogger(self._logger_name).warning(
                "Identity %s has a record the model cannot read", value
            )
            return result.validate_json("null")
        if kind:
            raise ERRORS[kind](value) from None
        return result.validate_json(value)

    async def get_voice_delivery(self, room_id: str, key_hash: str) -> VoiceDeliveryRecord | None:
        return await self._call(
            "get_voice_delivery", _OPTIONAL_VOICE_DELIVERY_RECORD, room_id, key_hash
        )

    async def claim_voice_delivery(self, record: VoiceDeliveryRecord) -> VoiceDeliveryRecord:
        record = roomkit.store.written.record(record)
        return await self._call("claim_voice_delivery", _VOICE_DELIVERY_RECORD, record)

    async def complete_voice_delivery(self, record: VoiceDeliveryRecord) -> bool:
        if record.outcome is None:
            raise ValueError("Completion requires an outcome")
        outcome = record.outcome.model_copy(update={"inbound": None})
        roomkit.store.written.texts("a voice delivery", {"outcome": outcome})
        record = record.model_copy(update={"outcome": outcome})
        return await self._call("complete_voice_delivery", _BOOL, record)

    async def close(self) -> None:
        await self._call("close", _NONE)

    async def create_room(self, room: Room) -> Room:
        room = roomkit.store.written.record(room)
        return await self._call("create_room", _ROOM, room)

    async def get_room(self, room_id: str) -> Room | None:
        return await self._call("get_room", _OPTIONAL_ROOM, room_id)

    async def update_room(self, room: Room) -> Room:
        room = roomkit.store.written.record(room)
        return await self._call("update_room", _ROOM, room)

    async def update_room_if(
        self,
        room: Room,
        *,
        status: RoomStatus,
        paused_at: datetime | None,
        last_activity_at: datetime | None,
    ) -> Room | None:
        room = roomkit.store.written.record(room)
        return await self._call(
            "update_room_if", _OPTIONAL_ROOM, room, status, paused_at, last_activity_at
        )

    async def room_exists(self, room_id: str) -> bool:
        return await self._call("room_exists", _BOOL, room_id)

    async def get_delivered_index(self, room_id: str) -> int:
        return await self._call("get_delivered_index", _INT, room_id)

    async def advance_delivered_index(
        self, room_id: str, index: int, *, force: bool = False
    ) -> bool:
        return await self._call("advance_delivered_index", _BOOL, room_id, index, force)

    async def get_private_state(self, room_id: str, key: str) -> dict[str, Any] | None:
        return await self._call("get_private_state", _STATE, room_id, key)

    async def set_private_state(self, room_id: str, key: str, value: dict[str, Any] | None) -> None:
        value = roomkit.store.written.private_state(room_id, key, value)
        await self._call("set_private_state", _NONE, room_id, key, value)

    async def patch_room_metadata(
        self, room_id: str, patch: dict[str, Any], *, unset: Any = ()
    ) -> Room | None:
        patch = roomkit.store.written.room_metadata(patch)
        return await self._call("patch_room_metadata", _OPTIONAL_ROOM, room_id, patch, list(unset))

    async def delete_room(self, room_id: str) -> bool:
        return await self._call("delete_room", _BOOL, room_id)

    async def list_rooms(self, offset: int = 0, limit: int = 50) -> list[Room]:
        _bounds(limit, offset)
        return await self._call("list_rooms", _ROOMS, offset, limit)

    async def find_rooms(
        self,
        organization_id: str | None = None,
        status: str | None = None,
        metadata_filter: dict[str, Any] | None = None,
        *,
        limit: int = 100,
        offset: int = 0,
    ) -> list[Room]:
        _bounds(limit, offset)
        return await self._call(
            "find_rooms", _ROOMS, organization_id, status, metadata_filter, limit, offset
        )

    async def find_latest_room(
        self, participant_id: str, channel_type: str | None = None, status: str | None = None
    ) -> Room | None:
        return await self._call(
            "find_latest_room", _OPTIONAL_ROOM, participant_id, channel_type, status
        )

    async def find_room_id_by_channel(
        self, channel_id: str, status: str | None = None
    ) -> str | None:
        return await self._call("find_room_id_by_channel", _OPTIONAL_STR, channel_id, status)

    async def find_room_id_by_binding(
        self,
        channel_id: str,
        participant_id: str,
        identity_id: str | None = None,
        room_filter: RoomFilter | None = None,
        *,
        recipient_key: str | None = None,
    ) -> str | None:
        return await self._call(
            "find_room_id_by_binding",
            _OPTIONAL_STR,
            channel_id,
            participant_id,
            identity_id,
            room_filter,
            recipient_key,
        )

    async def find_room_id_by_participant(
        self,
        channel_id: str,
        participant_id: str,
        identity_id: str | None = None,
        room_filter: RoomFilter | None = None,
    ) -> str | None:
        return await self._call(
            "find_room_id_by_participant",
            _OPTIONAL_STR,
            channel_id,
            participant_id,
            identity_id,
            room_filter,
        )

    async def find_room_ids_by_channel(
        self,
        channel_id: str,
        room_filter: RoomFilter | None = None,
        limit: int = 2,
        *,
        group: bool | None = None,
    ) -> list[str]:
        _bounds(limit)
        return await self._call(
            "find_room_ids_by_channel", _ROOM_IDS, channel_id, room_filter, limit, group
        )

    async def add_event(self, event: RoomEvent) -> RoomEvent:
        event = roomkit.store.written.event(event)
        return await self._call("add_event", _ROOM_EVENT, event)

    async def get_event(self, event_id: str) -> RoomEvent | None:
        return await self._call("get_event", _OPTIONAL_ROOM_EVENT, event_id)

    async def update_event(self, event: RoomEvent) -> RoomEvent:
        event = roomkit.store.written.event(event)
        return await self._call("update_event", _ROOM_EVENT, event)

    async def write_change_target(self, room_id: str, target: RoomEvent) -> None:
        target = roomkit.store.written.event(target)
        await self._call("write_change_target", _NONE, room_id, target)

    async def record_delivery_results(
        self, room_id: str, event_id: str, results: dict[str, Any]
    ) -> None:
        results = roomkit.store.written.delivery_results(results)
        await self._call("record_delivery_results", _NONE, room_id, event_id, results)

    async def delete_event(
        self, room_id: str, event_id: str, *, cascade_replies: bool = True
    ) -> list[RoomEvent]:
        return await self._call("delete_event", _ROOM_EVENTS, room_id, event_id, cascade_replies)

    async def list_events(
        self,
        room_id: str,
        offset: int = 0,
        limit: int = 50,
        visibility_filter: str | None = None,
        *,
        after_index: int | None = None,
        before_index: int | None = None,
        event_filter: EventFilter | None = None,
        newest_first: bool = False,
    ) -> list[RoomEvent]:
        _bounds(limit, offset)
        if event_filter is not None:
            event_filter = roomkit.store.written.record(event_filter)
        return await self._call(
            "list_events",
            _ROOM_EVENTS,
            room_id,
            offset,
            limit,
            visibility_filter,
            after_index,
            before_index,
            event_filter,
            newest_first,
        )

    async def get_thread_summaries(
        self, room_id: str, root_event_ids: list[str]
    ) -> dict[str, ThreadSummary]:
        return await self._call("get_thread_summaries", _SUMMARIES, room_id, root_event_ids)

    async def check_idempotency(self, room_id: str, key: str, *, channel_id: str | None) -> bool:
        return await self._call("check_idempotency", _BOOL, room_id, key, channel_id)

    async def get_event_by_idempotency_key(
        self, room_id: str, key: str, *, channel_id: str | None
    ) -> RoomEvent | None:
        return await self._call(
            "get_event_by_idempotency_key", _OPTIONAL_ROOM_EVENT, room_id, key, channel_id
        )

    async def get_event_count(self, room_id: str, event_filter: EventFilter | None = None) -> int:
        if event_filter is not None:
            event_filter = roomkit.store.written.record(event_filter)
        return await self._call("get_event_count", _INT, room_id, event_filter)

    async def add_event_auto_index(self, room_id: str, event: RoomEvent) -> RoomEvent:
        event = roomkit.store.written.event(event)
        roomkit.store.written.texts("an event", {"room_id": room_id})
        return await self._call("add_event_auto_index", _ROOM_EVENT, room_id, event)

    async def commit_event(
        self,
        room_id: str,
        event: RoomEvent,
        *,
        target: RoomEvent | None = None,
        activity: bool = True,
    ) -> RoomEvent:
        event = roomkit.store.written.event(event)
        target = roomkit.store.written.event(target)
        roomkit.store.written.texts("an event", {"room_id": room_id})
        return await self._call("commit_event", _ROOM_EVENT, room_id, event, target, activity)

    async def add_binding(self, binding: ChannelBinding) -> ChannelBinding:
        binding = roomkit.store.written.binding(binding)
        return await self._call("add_binding", _CHANNEL_BINDING, binding)

    async def update_binding(self, binding: ChannelBinding) -> ChannelBinding:
        binding = roomkit.store.written.binding(binding)
        return await self._call("update_binding", _CHANNEL_BINDING, binding)

    async def get_binding(self, room_id: str, channel_id: str) -> ChannelBinding | None:
        return await self._call("get_binding", _OPTIONAL_CHANNEL_BINDING, room_id, channel_id)

    async def binding_exists(self, room_id: str, channel_id: str) -> bool:
        return await self._call("binding_exists", _BOOL, room_id, channel_id)

    async def remove_binding(self, room_id: str, channel_id: str) -> bool:
        return await self._call("remove_binding", _BOOL, room_id, channel_id)

    async def list_bindings(self, room_id: str) -> list[ChannelBinding]:
        return await self._call("list_bindings", _CHANNEL_BINDINGS, room_id)

    async def add_participant(self, participant: Participant) -> Participant:
        participant = roomkit.store.written.record(participant)
        return await self._call("add_participant", _PARTICIPANT, participant)

    async def update_participant(self, participant: Participant) -> Participant:
        participant = roomkit.store.written.record(participant)
        return await self._call("update_participant", _PARTICIPANT, participant)

    async def get_participant(self, room_id: str, participant_id: str) -> Participant | None:
        return await self._call("get_participant", _OPTIONAL_PARTICIPANT, room_id, participant_id)

    async def delete_participant(self, room_id: str, participant_id: str) -> None:
        await self._call("delete_participant", _NONE, room_id, participant_id)

    async def list_participants(self, room_id: str) -> list[Participant]:
        return await self._call("list_participants", _PARTICIPANTS, room_id)

    async def mark_read(self, room_id: str, channel_id: str, event_id: str) -> None:
        roomkit.store.written.texts(
            "a read marker", {"room_id": room_id, "channel_id": channel_id, "event_id": event_id}
        )
        await self._call("mark_read", _NONE, room_id, channel_id, event_id)

    async def mark_all_read(self, room_id: str, channel_id: str) -> None:
        roomkit.store.written.texts("a read marker", {"room_id": room_id, "channel_id": channel_id})
        await self._call("mark_all_read", _NONE, room_id, channel_id)

    async def get_unread_count(self, room_id: str, channel_id: str) -> int:
        return await self._call("get_unread_count", _INT, room_id, channel_id)

    async def list_read_markers(self, room_id: str) -> dict[str, int]:
        return await self._call("list_read_markers", _MARKERS, room_id)

    async def create_identity(self, identity: Identity) -> Identity:
        identity = roomkit.store.written.record(identity)
        return await self._call("create_identity", _IDENTITY, identity)

    async def get_identity(self, identity_id: str) -> Identity | None:
        return await self._call("get_identity", _OPTIONAL_IDENTITY, identity_id)

    async def resolve_identity(
        self, channel_type: str, address: str, organization_id: str | None = None
    ) -> Identity | None:
        return await self._call(
            "resolve_identity", _OPTIONAL_IDENTITY, channel_type, address, organization_id
        )

    async def link_address(
        self, identity_id: str, channel_type: str, address: str, organization_id: str | None = None
    ) -> None:
        roomkit.store.written.texts(
            "an identity",
            {
                "identity_id": identity_id,
                "channel_type": channel_type,
                "address": address,
                "organization_id": organization_id,
            },
        )
        await self._call("link_address", _NONE, identity_id, channel_type, address, organization_id)

    async def unlink_address(
        self, identity_id: str, channel_type: str, address: str, organization_id: str | None = None
    ) -> None:
        await self._call(
            "unlink_address", _NONE, identity_id, channel_type, address, organization_id
        )

    async def get_verification(
        self, identity_id: str, organization_id: str | None = None
    ) -> Verification | None:
        return await self._call(
            "get_verification", _OPTIONAL_VERIFICATION, identity_id, organization_id
        )

    async def put_verification(self, verification: Verification) -> Verification:
        verification = roomkit.store.written.record(verification)
        return await self._call("put_verification", _VERIFICATION, verification)

    async def list_verifications_in_force(self) -> list[Verification]:
        return await self._call("list_verifications_in_force", _VERIFICATIONS)

    async def create_verification_request(
        self, request: VerificationRequest
    ) -> VerificationRequest:
        request = roomkit.store.written.record(request)
        return await self._call("create_verification_request", _VERIFICATION_REQUEST, request)

    async def update_verification_request(
        self, request: VerificationRequest
    ) -> VerificationRequest:
        request = roomkit.store.written.record(request)
        return await self._call("update_verification_request", _VERIFICATION_REQUEST, request)

    async def get_verification_request(self, request_id: str) -> VerificationRequest | None:
        return await self._call(
            "get_verification_request", _OPTIONAL_VERIFICATION_REQUEST, request_id
        )

    async def add_task(self, task: Task) -> Task:
        task = roomkit.store.written.record(task)
        return await self._call("add_task", _TASK, task)

    async def update_task(self, task: Task) -> Task:
        task = roomkit.store.written.record(task)
        return await self._call("update_task", _TASK, task)

    async def get_task(self, task_id: str) -> Task | None:
        return await self._call("get_task", _OPTIONAL_TASK, task_id)

    async def list_tasks(self, room_id: str, status: str | None = None) -> list[Task]:
        return await self._call("list_tasks", _TASKS, room_id, status)

    async def add_observation(self, observation: Observation) -> Observation:
        observation = roomkit.store.written.record(observation)
        return await self._call("add_observation", _OBSERVATION, observation)

    async def list_observations(self, room_id: str) -> list[Observation]:
        return await self._call("list_observations", _OBSERVATIONS, room_id)

    async def get_conversation(
        self, room_id: str, *, limit: int = 50, after_index: int | None = None
    ) -> list[RoomEvent]:
        _bounds(limit)
        return await self._call("get_conversation", _ROOM_EVENTS, room_id, limit, after_index)

    async def get_timeline(
        self,
        room_id: str,
        *,
        event_filter: EventFilter | None = None,
        limit: int = 50,
        after_index: int | None = None,
        newest_first: bool = False,
    ) -> list[RoomEvent]:
        _bounds(limit)
        if event_filter is not None:
            event_filter = roomkit.store.written.record(event_filter)
        return await self._call(
            "get_timeline", _ROOM_EVENTS, room_id, event_filter, limit, after_index, newest_first
        )

    async def load_room_context(
        self, room_id: str
    ) -> tuple[Room | None, list[ChannelBinding], list[Participant]]:
        return await self._call("load_room_context", _CONTEXT, room_id)
