"""RoomKit rules needed by the borrowed-client adapters.

The SDK owns record validation. Keep the small non-exported predicates here
in step with the SDK and check them in test_shared_clients.py.
"""

from __future__ import annotations

import hashlib
import math
from datetime import UTC, datetime
from typing import Any

import roomkit.store
from roomkit import (
    AddressLinkedError,
    EventIndexTakenError,
    EventNotFoundError,
    IdempotencyKeyTakenError,
    ParticipantExistsError,
    ParticipantNotFoundError,
    RoomAlreadyExistsError,
)
from roomkit.models import (
    DeleteContent,
    EventFilter,
    EventType,
    Participant,
    Room,
    RoomEvent,
    RoomStatus,
)
from roomkit.telemetry import TelemetryProvider
from roomkit.turns import TurnTimeouts

READ_BLOCK_S = 1.0


def refuse_unkept(record: str, **members: object) -> None:
    roomkit.store.written.texts(record, members)


def without_address(
    channel_addresses: dict[str, list[str]], channel_type: str, address: str
) -> dict[str, list[str]]:
    """*channel_addresses* without *address* under *channel_type*, a type left
    with no address dropped (``unlink_address``, RFC §5.6)."""
    kept = [held for held in channel_addresses.get(channel_type, []) if held != address]
    rest = {key: value for key, value in channel_addresses.items() if key != channel_type}
    return {**rest, channel_type: kept} if kept else rest


def sender_names(participant_id: str, identity_id: str | None) -> frozenset[str]:
    """The names a routing lookup knows the sender by (RFC §10.4 step 1): the
    address, and the identity the caller resolved it to."""
    return frozenset({participant_id} if identity_id is None else {participant_id, identity_id})


def participant_names(
    channel_id: str, participant_id: str, identity_id: str | None
) -> frozenset[str]:
    """The ids a participant record of the sender may hold on *channel_id*
    (RFC §10.4 step 1): the address, the identity the caller resolved it
    to, and the sender's own record there (:func:`own_record_id`), the one
    the identity step left them pending under (RFC §11.2)."""
    return sender_names(participant_id, identity_id) | {own_record_id(channel_id, participant_id)}


def deletes_edits(event: RoomEvent, target: RoomEvent | None) -> bool:
    """Whether committing *event* with *target* marks the target's edits
    deleted: *event* is a DELIVERED delete of it (RFC §10.3)."""
    return (
        target is not None
        and event.type == EventType.DELETE
        and isinstance(event.content, DeleteContent)
        and event.content.target_event_id == target.id
    )


def is_marked_deleted(event: RoomEvent) -> bool:
    """Whether *event* carries an accepted delete's mark (``metadata.deleted``)."""
    return event.metadata.get("deleted") is True


def room_taken(room_id: str) -> RoomAlreadyExistsError:
    """The refusal of a room created under an id the store holds (RFC §14.3)."""
    return RoomAlreadyExistsError(f"Room {room_id} already exists")


def target_gone(target: RoomEvent) -> EventNotFoundError:
    """The refusal of a write of *target*, which its room does not hold
    (RFC §14.3): a change's target (``commit_event``, the whole commit
    fails) or an update (``update_event``); nothing is written."""
    return EventNotFoundError(f"Event {target.id} is not in room {target.room_id}")


def participant_exists(participant: Participant) -> ParticipantExistsError:
    """The refusal of *participant*, whose id its room already has (RFC
    §5.5, §14.3): nothing is written."""
    return ParticipantExistsError(
        f"Participant {participant.id} is already in room {participant.room_id}"
    )


def participant_missing(participant: Participant) -> ParticipantNotFoundError:
    """The refusal of an update of *participant*, whose room has no record of
    its id (RFC §14.3): nothing is written."""
    return ParticipantNotFoundError(
        f"Participant {participant.id} is not in room {participant.room_id}"
    )


def key_taken(event: RoomEvent) -> IdempotencyKeyTakenError:
    """The refusal of *event*, whose key its source channel holds in its room
    for another event (RFC §13.4, §14.3): nothing is written."""
    return IdempotencyKeyTakenError(
        f"Idempotency key {event.idempotency_key!r} of channel {event.source.channel_id}"
        f" is taken in room {event.room_id}"
    )


def index_taken(event: RoomEvent) -> EventIndexTakenError:
    """The refusal of *event*, added at an index another event holds in its
    room (RFC §8.1, §14.3): nothing is written."""
    return EventIndexTakenError(
        f"Index {event.index} of room {event.room_id} is held by another event"
    )


def refuse_negative(**counts: int) -> None:
    """Refuse a read's negative count, its ``limit`` or its ``offset``,
    before anything is read and whatever the pagination mode, an offset a
    cursor ignores included (RFC §14.1, RMK-2582): the ``ValueError`` names
    the argument, ``"limit must not be negative, got -1"``."""
    for name, count in counts.items():
        if count < 0:
            raise ValueError(f"{name} must not be negative, got {count}")


def committed_state(room: Room, activity: bool) -> dict[str, Any]:
    """What a commit writes on *room* beside its counters, in the commit's
    transaction (RFC §5.1): an event the pipeline stores DELIVERED is the
    room's activity, which moves ``last_activity_at`` to the commit's
    instant and resumes a PAUSED room (ACTIVE, ``paused_at`` null); anything
    else writes nothing."""
    if not activity:
        return {}
    now = datetime.now(UTC)
    state: dict[str, Any] = {"timers": room.timers.model_copy(update={"last_activity_at": now})}
    if room.status is RoomStatus.PAUSED:
        state.update(status=RoomStatus.ACTIVE, paused_at=None, updated_at=now)
    return state


def room_holds(
    room: Room,
    status: RoomStatus,
    paused_at: datetime | None,
    last_activity_at: datetime | None,
) -> bool:
    """Whether *room* is still in *status* with *paused_at* and
    ``timers.last_activity_at`` *last_activity_at*: the state a timer
    transition was computed from (:meth:`ConversationStore.update_room_if`)."""
    return (
        room.status is status
        and room.paused_at == paused_at
        and room.timers.last_activity_at == last_activity_at
    )


def address_linked(channel_type: str) -> AddressLinkedError:
    """The refusal of an address another identity of the organization holds
    (RFC §5.6). The address is left out: the caller passed it."""
    return AddressLinkedError(
        f"This {channel_type} address is linked to another identity of the organization"
    )


def in_utc(value: datetime) -> datetime:
    """*value* in UTC, itself when it already is. A value without an offset
    is read as UTC: the serialized form never writes one, and a reader MAY
    read it so. ``ValueError`` for one whose UTC falls outside the years a
    datetime holds (1 to 9999), which has no form."""
    if value.tzinfo is UTC:
        return value
    if value.tzinfo is None:
        return value.replace(tzinfo=UTC)
    try:
        return value.astimezone(UTC)
    except OverflowError:
        raise ValueError("an instant whose UTC falls outside the years 1 to 9999") from None


def own_record_id(channel_id: str, sender_id: str) -> str:
    """The id of the record the identity step gives a sender it leaves
    pending (RFC §11.2): ``pending-`` and 16 hexadecimal digits of the
    SHA-256 of the channel id, U+001F and the sender id. One per sender and
    channel, so their next message finds it again, and never the id their
    channel gave, which may be an identity's or a participant's reached
    through other channels (RFC §5.5). The sender's address names it on
    that channel (``People``, routing's step 1, RFC §10.4).

    A lone surrogate, which no UTF-8 holds, is hashed as it is
    (``surrogatepass``) rather than raised: ``UnicodeEncodeError`` carries
    the whole address in its arguments, on the path that routes every
    inbound message; the store then refuses it, naming the record
    (RMK-2542)."""
    joined = "\x1f".join([channel_id, sender_id])
    digest = hashlib.sha256(joined.encode("utf-8", "surrogatepass")).hexdigest()
    return f"pending-{digest[:16]}"


def includes_blocked(event_filter: EventFilter | None) -> bool:
    """Whether a timeline read asked for the rows the room refused.

    ``None``, the default of every read, asks for the received rows only; so
    does a filter that leaves :attr:`EventFilter.include_blocked` unset.
    """
    return event_filter is not None and event_filter.include_blocked


def span_error(telemetry: TelemetryProvider, exc: BaseException) -> str:
    """What a span says of *exc*: its class's name, unless the kit's
    ``TelemetryConfig.record_sensitive_data`` asks for its text, which can
    quote a message or an address."""
    name = type(exc).__name__
    return (str(exc) or name) if telemetry._record_sensitive_data else name


def retry_delay(retry_count: int, base: float, maximum: float) -> float:
    """Seconds before retry number *retry_count* (from 1), doubling from
    *base* up to *maximum*: the formula of a binding's ``RetryPolicy`` (RFC
    §13.2) with its exponential base of 2. The exponent stops at 64, past
    any cap, so no retry count overflows it."""
    return min(base * 2.0 ** min(retry_count - 1, 64), maximum)


def check_retry_delays(base: float, maximum: float) -> None:
    """Refuse retry delays that are negative, infinite or out of order."""
    if not (math.isfinite(base) and math.isfinite(maximum)) or base < 0 or maximum < base:
        raise ValueError("retry delays must be finite, with 0 <= retry_delay <= max_retry_delay")


def call_bound(timeouts: TurnTimeouts) -> float:
    """How long one call of a broker or a registry waits for its peer: half
    the silence bound (5 s with the default bounds), so the beat or the read
    tried again at once lands inside the silence bound (RFC §10.6.8)."""
    return timeouts.heartbeat_timeout / 2


def read_block(timeouts: TurnTimeouts) -> float:
    """How long the broker holds the inbox's blocking read: a second, never
    over a beat's interval, so the read cut and tried again at once lands
    inside the silence bound too (RFC §10.6.8)."""
    return min(READ_BLOCK_S, timeouts.heartbeat_interval)
