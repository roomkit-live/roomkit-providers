//! The Python filter models correspond to SDK options, not stored records.

use roomkit::model::{
    ChannelId, ChannelType, EventId, EventType, ParticipantId, RoomStatus, Timestamp, Visibility,
};
use roomkit::{EventFilter, RoomFilter};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(remote = "EventFilter", deny_unknown_fields)]
struct EventFields {
    event_types: Option<Vec<EventType>>,
    exclude_types: Option<Vec<EventType>>,
    visibility: Option<Visibility>,
    source_channel_id: Option<ChannelId>,
    source_channel_type: Option<ChannelType>,
    correlation_id: Option<String>,
    participant_id: Option<ParticipantId>,
    responds_to: Option<EventId>,
    parent_event_id: Option<EventId>,
    top_level_only: bool,
    after_time: Option<Timestamp>,
    before_time: Option<Timestamp>,
    include_blocked: bool,
}

#[derive(Deserialize)]
pub(super) struct Events(#[serde(with = "EventFields")] pub(super) EventFilter);

#[derive(Deserialize)]
#[serde(remote = "RoomFilter", deny_unknown_fields)]
struct RoomFields {
    statuses: Option<Vec<RoomStatus>>,
    organization_id: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Rooms(#[serde(with = "RoomFields")] pub(super) RoomFilter);
