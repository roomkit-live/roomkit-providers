//! A value the database refuses in a write, on a real database: Python's tests
//! of the same names in `tests/test_store_postgres.py` (RMK-2542, RMK-2543,
//! RMK-2565). Postgres refuses a NUL in a JSON text (22P05), its
//! error's context quoting the JSON it read up to it, and a NUL in a text
//! (22021). The store refuses the write with Python's `ValueError` naming the
//! record and the SQLSTATE, never the value: not in the error, its text, its
//! debug form, its causes, the logs or a span. Each test skips itself without
//! `POSTGRES_DSN`.

#![expect(clippy::unwrap_used, reason = "a test fails on a broken fixture")]

mod support;
#[path = "support/warnings.rs"]
mod warnings;

use std::error::Error;
use std::fmt::Write as _;
use std::sync::Arc;

use pretty_assertions::assert_eq;
use roomkit::model::{
    ChannelBinding, ChannelId, ChannelType, EditContent, EventId, EventSource, EventType, Identity,
    IdentityId, Metadata, Observation, ObservationId, Participant, ParticipantId, Room, RoomEvent,
    RoomId, Task, TaskId, TextContent, Timestamp, Verification, VerificationRequest,
};
use roomkit::store::{
    AdvanceDeliveredIndexOptions, CommitEventOptions, DeleteEventOptions, FindLatestRoomOptions,
    FindRoomIdByBindingOptions, FindRoomIdByChannelOptions, FindRoomIdByParticipantOptions,
    FindRoomsOptions, GetEventCountOptions, GetVerificationOptions, LinkAddressOptions,
    ListEventsOptions, ListTasksOptions, PatchRoomMetadataOptions, ResolveIdentityOptions,
    UnlinkAddressOptions,
};
use roomkit::telemetry::{MockTelemetryProvider, TelemetryProvider};
use roomkit::{ConversationStore, StoreError};
use roomkit_providers_postgres::PostgresStore;
use serde_json::json;

use crate::support::{TempSchema, dsn};
use crate::warnings::Warnings;

/// What a refused value holds, which nothing the store returns or reports
/// may quote.
const SECRET: &str = "s3cr3t-token";

fn room_id() -> RoomId {
    RoomId::new("r1").unwrap()
}

fn channel() -> ChannelId {
    ChannelId::new("ch1").unwrap()
}

fn event() -> RoomEvent {
    RoomEvent::new(
        room_id(),
        EventSource::new(channel(), ChannelType::SMS),
        TextContent::new("hello"),
    )
}

/// A text holding the secret and a NUL, which a text column cannot hold.
fn nul_text() -> String {
    format!("{SECRET}\0")
}

/// A JSON object holding the secret and a NUL, which JSONB cannot hold.
fn with_nul() -> Metadata {
    serde_json::from_value(json!({"v": format!("{SECRET}\0")})).unwrap()
}

/// A store on a schema of its own, its spans read with their text (the kit's
/// `record_sensitive_data`), or `None` without `POSTGRES_DSN`.
async fn reporting() -> Option<(TempSchema, PostgresStore, Arc<MockTelemetryProvider>)> {
    dsn()?;
    let schema = TempSchema::new().await;
    let store = schema.initialized_store().await;
    let provider = Arc::new(MockTelemetryProvider::default());
    let handed: Arc<dyn TelemetryProvider> = Arc::<MockTelemetryProvider>::clone(&provider);
    store.set_telemetry(handed, true);
    Some((schema, store, provider))
}

/// Everything `error` shows of itself: its text and its debug form, and each
/// of its causes'.
fn shown(error: &StoreError) -> String {
    let mut text = format!("{error} {error:?}");
    let mut cause = error.source();
    while let Some(current) = cause {
        write!(text, " {current} {current:?}").unwrap();
        cause = current.source();
    }
    text
}

/// `refused`, the outcome of `write`, is the store's `ValueError` in `words`,
/// with no cause and nothing of the secret.
fn assert_withheld<T: std::fmt::Debug>(write: &str, refused: Result<T, StoreError>, words: &str) {
    let error = refused.unwrap_err();
    assert!(
        !shown(&error).contains(SECRET),
        "{write}: {}",
        shown(&error)
    );
    assert!(error.source().is_none(), "{write}: {error:?}");
    assert_eq!((write, error), (write, StoreError::Value(words.to_owned())));
}

/// A chain depth past the column's 32 bits, which the driver cannot encode.
const REFUSED_DEPTH: u32 = (1 << 31) + 4242;

/// Python: `test_a_value_the_driver_refuses_in_an_event_write_is_never_shown`
/// (RMK-2543): an event's insert and its rewrite whose chain depth the
/// driver cannot encode are refused naming the column and the SQLSTATE,
/// never the value; nothing is written. A U+0000, which the server refused
/// too, every store now refuses before it (roomkit-rs's store contract,
/// `a_text_holding_u_0000_is_never_written`).
#[tokio::test]
async fn a_value_the_driver_refuses_in_an_event_write_is_never_shown() {
    let Some((_schema, store, provider)) = reporting().await else {
        return;
    };
    store.create_room(Room::new(room_id())).await.unwrap();
    let kept = store
        .add_event_auto_index(&room_id(), event())
        .await
        .unwrap();
    let refusal = "an event's chain_depth holds a value the database refuses (22000)";

    let mut deep = event();
    deep.chain_depth = REFUSED_DEPTH;
    let added = store.add_event_auto_index(&room_id(), deep).await;
    let mut rewritten = kept.clone();
    rewritten.chain_depth = REFUSED_DEPTH;
    let updated = store.update_event(rewritten).await;
    for (write, refused) in [("add_event_auto_index", added), ("update_event", updated)] {
        let error = refused.unwrap_err();
        assert!(
            !shown(&error).contains(&REFUSED_DEPTH.to_string()),
            "{write}: {error:?}"
        );
        assert!(error.source().is_none(), "{write}: {error:?}");
        assert_eq!(
            (write, error),
            (write, StoreError::Value(refusal.to_owned()))
        );
    }

    let failed: Vec<(String, Option<String>)> = provider
        .spans()
        .into_iter()
        .filter(|span| span.status == "error")
        .map(|span| (span.name, span.error_message))
        .collect();
    let said = Some(refusal.to_owned());
    assert_eq!(
        failed,
        [
            ("store.add_event_auto_index".to_owned(), said.clone()),
            ("store.update_event".to_owned(), said),
        ]
    );
    let stored = store
        .list_events(&room_id(), ListEventsOptions::default())
        .await
        .unwrap();
    assert_eq!(stored, [kept]);
}

/// An index past the column's 32 bits, which the driver cannot encode.
const REFUSED_INDEX: u64 = (1 << 31) + 4242;

/// The last index the column takes: the room's next one past it does not.
const LAST_INDEX: u64 = (1 << 31) - 1;

/// `refused`, the outcome of `write` with `index`, is the store's
/// `ValueError` in `words`, with no cause and the index nowhere.
fn assert_index_withheld<T: std::fmt::Debug>(
    write: &str,
    index: u64,
    refused: Result<T, StoreError>,
    words: &str,
) {
    let error = refused.unwrap_err();
    let shown = shown(&error);
    assert!(
        !shown.contains(&index.to_string()) && !shown.contains(&(index + 1).to_string()),
        "{write} at {index}: {shown}"
    );
    assert!(error.source().is_none(), "{write} at {index}: {error:?}");
    assert_eq!(
        (write, index, error),
        (write, index, StoreError::Value(words.to_owned()))
    );
}

/// Python's `PostgresStore`, probed on roomkit main 663543e2f (RMK-2576): an
/// index the `INTEGER` column cannot take is refused naming the event and
/// the SQLSTATE, never the value, and nothing is written. An add fails in its
/// observe of the room's next index, before its insert, naming the event
/// alone; a rewrite fails in its `UPDATE`, naming the index, or, at the
/// column's last index, in the observe after it, naming the event alone. An
/// add at the room's next index takes it whatever index it carried.
#[tokio::test]
async fn an_index_past_the_column_is_refused_as_python_refuses_it() {
    let Some((_schema, store, _provider)) = reporting().await else {
        return;
    };
    store.create_room(Room::new(room_id())).await.unwrap();
    let kept = store
        .add_event_auto_index(&room_id(), event())
        .await
        .unwrap();
    let the_event = "an event holds a value the database refuses (22000)";
    let its_index = "an event's index holds a value the database refuses (22000)";

    for index in [REFUSED_INDEX, LAST_INDEX] {
        let added = store.add_event(RoomEvent { index, ..event() }).await;
        assert_index_withheld("add_event", index, added, the_event);
    }
    for (index, words) in [(REFUSED_INDEX, its_index), (LAST_INDEX, the_event)] {
        let moved = RoomEvent {
            index,
            ..kept.clone()
        };
        let updated = store.update_event(moved.clone()).await;
        assert_index_withheld("update_event", index, updated, words);
        let edit = RoomEvent {
            r#type: EventType::Edit,
            content: EditContent::new(kept.id.clone(), TextContent::new("v2")).into(),
            ..event()
        };
        let options = CommitEventOptions {
            target: Some(moved.clone()),
            ..CommitEventOptions::default()
        };
        let committed = store.commit_event(&room_id(), edit, options).await;
        assert_index_withheld("commit_event", index, committed, words);
        let written = store.write_change_target(&room_id(), moved).await;
        assert_index_withheld("write_change_target", index, written, words);
    }
    let auto = store
        .add_event_auto_index(
            &room_id(),
            RoomEvent {
                index: REFUSED_INDEX,
                ..event()
            },
        )
        .await
        .unwrap();

    let stored = store
        .list_events(&room_id(), ListEventsOptions::default())
        .await
        .unwrap();
    assert_eq!((auto.index, stored), (1, vec![kept, auto]));
}

/// The words of a refusal of a write of `record`, in `code`.
fn refused(record: &str, code: &str) -> String {
    format!("{record} holds a value the database refuses ({code})")
}

/// The room's writes, each refused a NUL in a text or in a JSON member.
async fn the_room_writes_are_refused(store: &PostgresStore, room: &Room) {
    let mut held = room.clone();
    held.metadata = with_nul();
    let mut json = Room::new(RoomId::new("r2").unwrap());
    json.metadata = with_nul();
    assert_withheld(
        "create_room",
        store.create_room(json).await,
        &refused("a room", "22P05"),
    );
    let mut text = Room::new(RoomId::new("r3").unwrap());
    text.organization_id = Some(nul_text());
    assert_withheld(
        "create_room",
        store.create_room(text).await,
        &refused("a room", "22021"),
    );
    let rewritten = store.update_room(held.clone()).await;
    assert_withheld("update_room", rewritten, &refused("a room", "22P05"));
    let (status, paused_at) = (room.status, room.paused_at);
    let last_activity_at = room.timers.last_activity_at;
    let compared = store
        .update_room_if(held, status, paused_at, last_activity_at)
        .await;
    assert_withheld("update_room_if", compared, &refused("a room", "22P05"));
    let patched = store
        .patch_room_metadata(&room_id(), with_nul(), PatchRoomMetadataOptions::default())
        .await;
    assert_withheld("patch_room_metadata", patched, &refused("a room", "22P05"));
    let private = store
        .set_private_state(&room_id(), "k", Some(with_nul()))
        .await;
    let words = refused("a room's private state", "22P05");
    assert_withheld("set_private_state", private, &words);
}

/// The members' writes, each refused a NUL in a text or in a JSON member.
async fn the_member_writes_are_refused(store: &PostgresStore) {
    let mut named = Participant::new(ParticipantId::new("p2").unwrap(), room_id(), channel());
    named.display_name = Some(nul_text());
    let added = store.add_participant(named).await;
    assert_withheld("add_participant", added, &refused("a participant", "22021"));
    let mut held = Participant::new(ParticipantId::new("p1").unwrap(), room_id(), channel());
    held.metadata = with_nul();
    let updated = store.update_participant(held).await;
    assert_withheld(
        "update_participant",
        updated,
        &refused("a participant", "22P05"),
    );
    let mut binding =
        ChannelBinding::new(ChannelId::new("c2").unwrap(), room_id(), ChannelType::SMS);
    binding.metadata = with_nul();
    let added = store.add_binding(binding).await;
    assert_withheld("add_binding", added, &refused("a binding", "22P05"));
    let mut binding = ChannelBinding::new(channel(), room_id(), ChannelType::SMS);
    binding.metadata = with_nul();
    let updated = store.update_binding(binding).await;
    assert_withheld("update_binding", updated, &refused("a binding", "22P05"));
}

/// An identity's, a task's and an observation's writes, each refused a NUL in
/// a text or in a JSON member.
async fn the_other_writes_are_refused(store: &PostgresStore) {
    let mut identity = Identity::new(IdentityId::new("i1").unwrap());
    identity.metadata = with_nul();
    let created = store.create_identity(identity).await;
    assert_withheld("create_identity", created, &refused("an identity", "22P05"));
    let mut identity = Identity::new(IdentityId::new("i2").unwrap());
    identity.display_name = Some(nul_text());
    let created = store.create_identity(identity).await;
    assert_withheld("create_identity", created, &refused("an identity", "22021"));
    let mut task = Task::new(TaskId::new("t2").unwrap(), room_id(), "t2");
    task.metadata = with_nul();
    assert_withheld(
        "add_task",
        store.add_task(task).await,
        &refused("a task", "22P05"),
    );
    let mut task = Task::new(TaskId::new("t1").unwrap(), room_id(), "t1");
    task.metadata = with_nul();
    assert_withheld(
        "update_task",
        store.update_task(task).await,
        &refused("a task", "22P05"),
    );
    let mut observation = Observation::new(
        ObservationId::new("o1").unwrap(),
        room_id(),
        channel(),
        "calm",
    );
    observation.metadata = with_nul();
    let added = store.add_observation(observation).await;
    assert_withheld(
        "add_observation",
        added,
        &refused("an observation", "22P05"),
    );
}

/// An identity's address writes, each refused a NUL in the address; the
/// identity i3 stays as stored, its addresses included.
async fn the_address_writes_are_refused(store: &PostgresStore) {
    let identity_id = IdentityId::new("i3").unwrap();
    let mut identity = Identity::new(identity_id.clone());
    identity.link(ChannelType::SMS, "+1555");
    store.create_identity(identity.clone()).await.unwrap();
    let words = refused("an identity", "22021");
    let linked = store
        .link_address(
            &identity_id,
            &ChannelType::SMS,
            &nul_text(),
            LinkAddressOptions::default(),
        )
        .await;
    assert_withheld("link_address", linked, &words);
    let options = UnlinkAddressOptions::default();
    let unlinked = store
        .unlink_address(&identity_id, &ChannelType::SMS, &nul_text(), options)
        .await;
    assert_withheld("unlink_address", unlinked, &words);
    let stored = store.get_identity(&identity_id).await.unwrap();
    assert_eq!(stored, Some(identity));
}

/// A read of an identity by its address, the read markers' writes and the
/// deletes by an id, each refused a NUL in a text.
async fn the_lookups_markers_and_deletes_are_refused(store: &PostgresStore) {
    let options = ResolveIdentityOptions::default();
    let resolved = store
        .resolve_identity(&ChannelType::SMS, &nul_text(), options)
        .await;
    let words = refused("an identity", "22021");
    assert_withheld("resolve_identity", resolved, &words);
    let event_id = EventId::new(nul_text()).unwrap();
    let marked = store.mark_read(&room_id(), &channel(), &event_id).await;
    let words = refused("a read marker", "22021");
    assert_withheld("mark_read", marked, &words);
    let channel_id = ChannelId::new(nul_text()).unwrap();
    let marked = store.mark_all_read(&room_id(), &channel_id).await;
    assert_withheld("mark_all_read", marked, &words);
    let deleted = store.delete_room(&RoomId::new(nul_text()).unwrap()).await;
    assert_withheld("delete_room", deleted, &refused("a room", "22021"));
    let participant_id = ParticipantId::new(nul_text()).unwrap();
    let deleted = store.delete_participant(&room_id(), &participant_id).await;
    let words = refused("a participant", "22021");
    assert_withheld("delete_participant", deleted, &words);
    let removed = store.remove_binding(&room_id(), &channel_id).await;
    assert_withheld("remove_binding", removed, &refused("a binding", "22021"));
}

/// The reads of a room by its id or its channel and of an event by its key,
/// each refused a NUL in a text.
async fn the_reads_by_an_id_or_a_key_are_refused(store: &PostgresStore) {
    let read = store.get_room(&RoomId::new(nul_text()).unwrap()).await;
    assert_withheld("get_room", read, &refused("a room", "22021"));
    let channel_id = ChannelId::new(nul_text()).unwrap();
    let options = FindRoomIdByChannelOptions::default();
    let found = store.find_room_id_by_channel(&channel_id, options).await;
    let words = refused("a room", "22021");
    assert_withheld("find_room_id_by_channel", found, &words);
    let words = refused("an event", "22021");
    let held = store.check_idempotency(&room_id(), &nul_text(), None).await;
    assert_withheld("check_idempotency", held, &words);
    let read = store
        .get_event_by_idempotency_key(&room_id(), &nul_text(), Some(&channel()))
        .await;
    assert_withheld("get_event_by_idempotency_key", read, &words);
}

/// A room id holding a NUL.
fn nul_room() -> RoomId {
    RoomId::new(nul_text()).unwrap()
}

/// The reads of a room, its private state, its bindings and its
/// participants, each refused a NUL in a text.
async fn the_room_reads_are_refused(store: &PostgresStore) {
    let room = refused("a room", "22021");
    assert_withheld("room_exists", store.room_exists(&nul_room()).await, &room);
    let read = store.get_delivered_index(&nul_room()).await;
    assert_withheld("get_delivered_index", read, &room);
    let options = AdvanceDeliveredIndexOptions::default();
    let advanced = store.advance_delivered_index(&nul_room(), 1, options).await;
    assert_withheld("advance_delivered_index", advanced, &room);
    let options = FindRoomsOptions {
        organization_id: Some(nul_text()),
        ..FindRoomsOptions::default()
    };
    assert_withheld("find_rooms", store.find_rooms(options).await, &room);
    let participant_id = ParticipantId::new(nul_text()).unwrap();
    let options = FindLatestRoomOptions::default();
    let found = store.find_latest_room(&participant_id, options).await;
    assert_withheld("find_latest_room", found, &room);
    let nul_channel = ChannelId::new(nul_text()).unwrap();
    let options = FindRoomIdByBindingOptions::default();
    let found = store
        .find_room_id_by_binding(&nul_channel, "p1", options)
        .await;
    assert_withheld("find_room_id_by_binding", found, &room);
    let options = FindRoomIdByParticipantOptions {
        identity_id: Some(IdentityId::new(nul_text()).unwrap()),
        ..FindRoomIdByParticipantOptions::default()
    };
    let found = store
        .find_room_id_by_participant(&channel(), "p1", options)
        .await;
    assert_withheld("find_room_id_by_participant", found, &room);
    let read = store.load_room_context(&nul_room()).await;
    assert_withheld("load_room_context", read, &room);
    let read = store.get_private_state(&room_id(), &nul_text()).await;
    let words = refused("a room's private state", "22021");
    assert_withheld("get_private_state", read, &words);
    let binding = refused("a binding", "22021");
    let held = store.binding_exists(&room_id(), &nul_channel).await;
    assert_withheld("binding_exists", held, &binding);
    let read = store.get_binding(&room_id(), &nul_channel).await;
    assert_withheld("get_binding", read, &binding);
    assert_withheld(
        "list_bindings",
        store.list_bindings(&nul_room()).await,
        &binding,
    );
    let participant = refused("a participant", "22021");
    let read = store.get_participant(&room_id(), &participant_id).await;
    assert_withheld("get_participant", read, &participant);
    let read = store.list_participants(&nul_room()).await;
    assert_withheld("list_participants", read, &participant);
}

/// The reads of the timeline and of the read markers, and the event writes'
/// statements of their room, each refused a NUL in a text.
async fn the_timeline_reads_are_refused(store: &PostgresStore) {
    let words = refused("an event", "22021");
    let nul_event = EventId::new(nul_text()).unwrap();
    assert_withheld("get_event", store.get_event(&nul_event).await, &words);
    let read = store
        .list_events(&nul_room(), ListEventsOptions::default())
        .await;
    assert_withheld("list_events", read, &words);
    let read = store
        .get_thread_summaries(&room_id(), std::slice::from_ref(&nul_event))
        .await;
    assert_withheld("get_thread_summaries", read, &words);
    let read = store
        .get_event_count(&nul_room(), GetEventCountOptions::default())
        .await;
    assert_withheld("get_event_count", read, &words);
    let options = DeleteEventOptions::default();
    let deleted = store.delete_event(&room_id(), &nul_event, options).await;
    assert_withheld("delete_event", deleted, &words);
    let options = CommitEventOptions::default();
    let committed = store.commit_event(&nul_room(), event(), options).await;
    assert_withheld("commit_event", committed, &words);
    let added = store.add_event_auto_index(&nul_room(), event()).await;
    assert_withheld("add_event_auto_index", added, &words);
    let written = store.write_change_target(&nul_room(), event()).await;
    assert_withheld("write_change_target", written, &words);
    let marker = refused("a read marker", "22021");
    let nul_channel = ChannelId::new(nul_text()).unwrap();
    let read = store.get_unread_count(&room_id(), &nul_channel).await;
    assert_withheld("get_unread_count", read, &marker);
    let read = store.list_read_markers(&nul_room()).await;
    assert_withheld("list_read_markers", read, &marker);
}

/// The reads of an identity, a verification, a verification request, the
/// tasks and the observations, each refused a NUL in a text.
async fn the_side_record_reads_are_refused(store: &PostgresStore) {
    let identity_id = IdentityId::new(nul_text()).unwrap();
    let read = store.get_identity(&identity_id).await;
    assert_withheld("get_identity", read, &refused("an identity", "22021"));
    let options = GetVerificationOptions::default();
    let read = store.get_verification(&identity_id, options).await;
    assert_withheld(
        "get_verification",
        read,
        &refused("a verification", "22021"),
    );
    let read = store.get_verification_request(&nul_text()).await;
    let words = refused("a verification request", "22021");
    assert_withheld("get_verification_request", read, &words);
    let task = refused("a task", "22021");
    let read = store.get_task(&TaskId::new(nul_text()).unwrap()).await;
    assert_withheld("get_task", read, &task);
    let read = store
        .list_tasks(&nul_room(), ListTasksOptions::default())
        .await;
    assert_withheld("list_tasks", read, &task);
    let read = store.list_observations(&nul_room()).await;
    assert_withheld(
        "list_observations",
        read,
        &refused("an observation", "22021"),
    );
}

/// A verification request of the room r1, under `id`.
fn verification_request(id: &str) -> VerificationRequest {
    let at: Timestamp = "2026-01-01T12:00:00Z".parse().unwrap();
    let expires_at: Timestamp = "2026-01-01T12:05:00Z".parse().unwrap();
    let identity_id = IdentityId::new("i1").unwrap();
    VerificationRequest::new(
        id,
        identity_id,
        room_id(),
        channel(),
        "otp",
        "h",
        at,
        at,
        expires_at,
        3,
    )
}

/// A verification's and a verification request's writes, each refused a NUL
/// in a text or in a JSON member; the request q1 stays as stored. The words
/// are not yet checked against Python's, whose lot is to come.
async fn the_verification_writes_are_refused(store: &PostgresStore, held: &VerificationRequest) {
    let mut verification = Verification::new(IdentityId::new("i1").unwrap());
    verification.method = Some(nul_text());
    let put = store.put_verification(verification).await;
    assert_withheld("put_verification", put, &refused("a verification", "22P05"));
    let mut request = verification_request("q2");
    request.method = nul_text();
    let created = store.create_verification_request(request).await;
    let words = refused("a verification request", "22P05");
    assert_withheld("create_verification_request", created, &words);
    let created = store
        .create_verification_request(verification_request(&nul_text()))
        .await;
    let words = refused("a verification request", "22021");
    assert_withheld("create_verification_request", created, &words);
    let mut request = held.clone();
    request.method = nul_text();
    let updated = store.update_verification_request(request).await;
    let words = refused("a verification request", "22P05");
    assert_withheld("update_verification_request", updated, &words);
    let identity_id = IdentityId::new("i1").unwrap();
    let options = GetVerificationOptions::default();
    let stored = store.get_verification(&identity_id, options).await.unwrap();
    let requests = (
        store.get_verification_request("q1").await.unwrap(),
        store.get_verification_request("q2").await.unwrap(),
    );
    assert_eq!((stored, requests), (None, (Some(held.clone()), None)));
}

/// Python: `test_a_value_postgres_refuses_is_named_by_its_record_never_quoted`
/// (RMK-2542): a write of a room, its private state, a binding, a participant,
/// an identity or its addresses, a task, an observation, a verification, a
/// verification request or a read marker, a delete by an id, and a read by an
/// id, an address, a channel or a key, each given a value the database
/// refuses, is refused naming the record and the SQLSTATE; nothing is
/// written.
#[tokio::test]
async fn a_value_postgres_refuses_is_named_by_its_record_never_quoted() {
    let Some((_schema, store, provider)) = reporting().await else {
        return;
    };
    let room = Room::new(room_id());
    store.create_room(room.clone()).await.unwrap();
    let participant = Participant::new(ParticipantId::new("p1").unwrap(), room_id(), channel());
    store.add_participant(participant).await.unwrap();
    let binding = ChannelBinding::new(channel(), room_id(), ChannelType::SMS);
    store.add_binding(binding).await.unwrap();
    let task = Task::new(TaskId::new("t1").unwrap(), room_id(), "t1");
    store.add_task(task.clone()).await.unwrap();
    let request = verification_request("q1");
    store
        .create_verification_request(request.clone())
        .await
        .unwrap();
    let held = store.get_room(&room_id()).await.unwrap();
    let (logs, capture) = Warnings::capture();

    the_room_writes_are_refused(&store, &room).await;
    the_member_writes_are_refused(&store).await;
    the_other_writes_are_refused(&store).await;
    the_address_writes_are_refused(&store).await;
    the_verification_writes_are_refused(&store, &request).await;
    the_lookups_markers_and_deletes_are_refused(&store).await;
    the_reads_by_an_id_or_a_key_are_refused(&store).await;
    the_room_reads_are_refused(&store).await;
    the_timeline_reads_are_refused(&store).await;
    the_side_record_reads_are_refused(&store).await;
    drop(capture);

    assert_eq!(logs.containing(SECRET), Vec::<String>::new());
    // The identities', the tasks', the observations', the verifications' and
    // the read markers' operations and the lookups of a room by a channel, a
    // binding, a participant or a key have no span.
    let failed: Vec<(String, Option<String>)> = provider
        .spans()
        .into_iter()
        .filter(|span| span.status == "error")
        .map(|span| (span.name, span.error_message))
        .collect();
    let said = |operation: &str, record: &str, code: &str| {
        (format!("store.{operation}"), Some(refused(record, code)))
    };
    assert_eq!(
        failed,
        [
            said("create_room", "a room", "22P05"),
            said("create_room", "a room", "22021"),
            said("update_room", "a room", "22P05"),
            said("update_room_if", "a room", "22P05"),
            said("patch_room_metadata", "a room", "22P05"),
            said("set_private_state", "a room's private state", "22P05"),
            said("add_participant", "a participant", "22021"),
            said("update_participant", "a participant", "22P05"),
            said("add_binding", "a binding", "22P05"),
            said("update_binding", "a binding", "22P05"),
            said("delete_room", "a room", "22021"),
            said("delete_participant", "a participant", "22021"),
            said("remove_binding", "a binding", "22021"),
            said("get_room", "a room", "22021"),
            said("get_event_by_idempotency_key", "an event", "22021"),
            said("room_exists", "a room", "22021"),
            said("get_delivered_index", "a room", "22021"),
            said("advance_delivered_index", "a room", "22021"),
            said("find_rooms", "a room", "22021"),
            said("load_room_context", "a room", "22021"),
            said("get_private_state", "a room's private state", "22021"),
            said("binding_exists", "a binding", "22021"),
            said("get_binding", "a binding", "22021"),
            said("list_bindings", "a binding", "22021"),
            said("get_participant", "a participant", "22021"),
            said("list_participants", "a participant", "22021"),
            said("get_event", "an event", "22021"),
            said("list_events", "an event", "22021"),
            said("get_thread_summaries", "an event", "22021"),
            said("get_event_count", "an event", "22021"),
            said("delete_event", "an event", "22021"),
            said("commit_event", "an event", "22021"),
            said("add_event_auto_index", "an event", "22021"),
            said("write_change_target", "an event", "22021"),
        ]
    );
    assert_eq!(store.get_room(&room_id()).await.unwrap(), held);
    let private = store.get_private_state(&room_id(), "k").await.unwrap();
    let identity = store
        .get_identity(&IdentityId::new("i1").unwrap())
        .await
        .unwrap();
    let observations = store.list_observations(&room_id()).await.unwrap();
    assert_eq!((private, identity, observations.len()), (None, None, 0));
    let stored = store.get_task(&task.id).await.unwrap();
    assert_eq!(stored.map(|stored| stored.metadata), Some(Metadata::new()));
}
