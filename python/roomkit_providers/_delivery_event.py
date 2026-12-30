"""Project a room event onto the delivery fields that can cross the binding."""

from __future__ import annotations

from roomkit.models import ChannelData, EventContent, EventSource, RoomEvent


def delivery_event(event: RoomEvent, content: EventContent, *, threaded: bool = False) -> RoomEvent:
    """Exclude local objects and routing state, retaining the original event identity."""
    sent = RoomEvent(
        id=event.id,
        room_id=event.room_id,
        created_at=event.created_at,
        source=EventSource(
            channel_id=event.source.channel_id,
            channel_type=event.source.channel_type,
            direction=event.source.direction,
        ),
        content=content,
    )
    if threaded and event.channel_data and event.channel_data.thread_id:
        sent.channel_data = ChannelData(thread_id=event.channel_data.thread_id)
    return sent
