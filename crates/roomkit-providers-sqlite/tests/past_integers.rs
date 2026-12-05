//! Python: `tests/test_store_binding_contract.py::test_an_index_past_the_database_s_integer_is_refused`
//! and `test_a_read_bound_past_the_database_s_integer_is_refused` (RMK-2578):
//! an index, a cursor, a limit or an offset past SQLite's 64-bit integer is
//! refused as Python's `SQLiteStore` refuses the `OverflowError` sqlite3
//! raises binding it: the stores' `ValueError` naming the record or its
//! column and that class, never the value, nothing written. The bound is the
//! database's: roomkit-rs's in-memory store takes any index and any bound.

#![expect(clippy::unwrap_used, reason = "a test fails on a broken fixture")]

mod support;

use std::error::Error as _;
use std::fmt::Write as _;

use pretty_assertions::assert_eq;
use roomkit::model::{
    ChannelId, ChannelType, EditContent, EventSource, EventType, Metadata, Room, RoomEvent, RoomId,
    TextContent,
};
use roomkit::store::{
    AdvanceDeliveredIndexOptions, CommitEventOptions, FindRoomIdsByChannelOptions,
    FindRoomsOptions, ListEventsOptions, ListRoomsOptions,
};
use roomkit::{ConversationStore, StoreError};
use roomkit_providers_sqlite::{SearchEventsOptions, SqliteStore, SqliteStoreOptions};
use serde_json::json;

use crate::support::TempFile;

/// An index, a cursor or a bound past SQLite's 64-bit integer.
const PAST: u64 = (1 << 63) + 4242;

/// The last index SQLite's integer holds: the room's next one past it does
/// not.
const LAST: u64 = (1 << 63) - 1;

/// Python's words for a value of `what` sqlite3 cannot bind.
fn refused(what: &str) -> StoreError {
    StoreError::Value(format!(
        "{what} holds a value the database refuses (OverflowError)"
    ))
}

/// What `error` shows, its causes included.
fn shown(error: &StoreError) -> String {
    let mut text = format!("{error} {error:?}");
    let mut cause = error.source();
    while let Some(current) = cause {
        write!(text, " {current} {current:?}").unwrap();
        cause = current.source();
    }
    text
}

/// `outcome`, of `door` with `value`, is the store's `ValueError` naming
/// `what`, with no cause and the value nowhere.
fn assert_refused<T: std::fmt::Debug>(
    door: &str,
    value: u64,
    outcome: Result<T, StoreError>,
    what: &str,
) {
    let error = outcome.unwrap_err();
    let shown = shown(&error);
    for written in [value, value.wrapping_add(1)] {
        assert!(!shown.contains(&written.to_string()), "{door}: {shown}");
    }
    assert!(error.source().is_none(), "{door}: {error:?}");
    assert_eq!((door, error), (door, refused(what)));
}

/// A store on a file of its own, with the room `room_1`.
async fn store(file: &TempFile) -> (SqliteStore, RoomId) {
    let store = SqliteStore::new(SqliteStoreOptions {
        path: file.path().into(),
    });
    let room = RoomId::new("room_1").unwrap();
    store.create_room(Room::new(room.clone())).await.unwrap();
    (store, room)
}

/// A message of the room on SMS.
fn event(room: &RoomId, body: &str) -> RoomEvent {
    RoomEvent::new(
        room.clone(),
        EventSource::new(ChannelId::new("sms").unwrap(), ChannelType::SMS),
        TextContent::new(body),
    )
}

/// An edit of `target`, the commit whose target it rewrites.
fn edit_of(room: &RoomId, target: &RoomEvent) -> RoomEvent {
    RoomEvent {
        r#type: EventType::Edit,
        content: EditContent::new(target.id.clone(), TextContent::new("v2")).into(),
        ..event(room, "edit")
    }
}

/// What the room holds: its events, as stored, and its delivery cursor.
async fn held(store: &SqliteStore, room: &RoomId) -> (Vec<RoomEvent>, i64) {
    let events = store
        .list_events(room, ListEventsOptions::default())
        .await
        .unwrap();
    (events, store.get_delivered_index(room).await.unwrap())
}

/// Python's `SQLiteStore` on the fix (RMK-2578): an index past SQLite's
/// integer is refused naming the event's index on a write of its row, the
/// room on its delivery cursor, the event on a read after it; at the last
/// index, the room's next index past it is refused naming the event alone.
/// Nothing is written either way.
#[tokio::test]
async fn an_index_past_the_database_s_integer_is_refused_as_python_refuses_it() {
    let file = TempFile::new("past-integers");
    let (store, room) = store(&file).await;
    let kept = store
        .add_event_auto_index(&room, event(&room, "kept"))
        .await
        .unwrap();

    for (index, its_row) in [(PAST, "an event's index"), (LAST, "an event")] {
        let added = store.add_event(RoomEvent {
            index,
            ..event(&room, "added")
        });
        assert_refused("add_event", index, added.await, its_row);
        let moved = RoomEvent {
            index,
            ..kept.clone()
        };
        let updated = store.update_event(moved.clone()).await;
        assert_refused("update_event", index, updated, its_row);
        let options = CommitEventOptions {
            target: Some(moved.clone()),
            ..CommitEventOptions::default()
        };
        let committed = store
            .commit_event(&room, edit_of(&room, &kept), options)
            .await;
        assert_refused("a change's target", index, committed, its_row);
        let written = store.write_change_target(&room, moved).await;
        assert_refused("write_change_target", index, written, its_row);
    }
    for force in [true, false] {
        let options = AdvanceDeliveredIndexOptions { force };
        let advanced = store.advance_delivered_index(&room, PAST, options).await;
        assert_refused("advance_delivered_index", PAST, advanced, "a room");
    }
    let after = ListEventsOptions {
        after_index: Some(PAST),
        ..ListEventsOptions::default()
    };
    let read = store.list_events(&room, after).await;
    assert_refused("list_events after it", PAST, read, "an event");

    assert_eq!(held(&store, &room).await, (vec![kept], -1));
}

/// Python's `SQLiteStore` on the fix (RMK-2578): with the room's next index
/// at SQLite's last integer, an add at it and a commit are refused naming
/// the event, the next index past it unwritable, nothing written.
#[tokio::test]
async fn a_room_at_the_last_index_takes_no_event_at_its_next_one() {
    let file = TempFile::new("past-integers-next");
    let (store, room) = store(&file).await;
    let before_last = store
        .add_event(RoomEvent {
            index: LAST - 1,
            ..event(&room, "before the last")
        })
        .await
        .unwrap();

    let added = store
        .add_event_auto_index(&room, event(&room, "added"))
        .await;
    assert_refused("add_event_auto_index", LAST, added, "an event");
    let committed = store
        .commit_event(
            &room,
            event(&room, "committed"),
            CommitEventOptions::default(),
        )
        .await;
    assert_refused("commit_event", LAST, committed, "an event");

    assert_eq!(held(&store, &room).await, (vec![before_last], -1));
}

/// Python's `SQLiteStore` on the fix (RMK-2578): a limit, an offset or a
/// cursor past SQLite's integer is refused naming the record the read
/// reads. A page after a cursor binds no offset: it is not refused.
#[tokio::test]
async fn a_read_bound_past_the_database_s_integer_is_refused_as_python_refuses_it() {
    let file = TempFile::new("past-integers-reads");
    let (store, room) = store(&file).await;
    let kept = store
        .add_event_auto_index(&room, event(&room, "kept"))
        .await
        .unwrap();
    let events = |options: ListEventsOptions| store.list_events(&room, options);
    let rooms = |options: FindRoomsOptions| store.find_rooms(options);

    let page = ListRoomsOptions {
        limit: PAST,
        ..ListRoomsOptions::default()
    };
    assert_refused(
        "list_rooms limit",
        PAST,
        store.list_rooms(page).await,
        "a room",
    );
    let page = ListRoomsOptions {
        offset: PAST,
        ..ListRoomsOptions::default()
    };
    assert_refused(
        "list_rooms offset",
        PAST,
        store.list_rooms(page).await,
        "a room",
    );
    let found = rooms(FindRoomsOptions {
        limit: PAST,
        ..FindRoomsOptions::default()
    });
    assert_refused("find_rooms limit", PAST, found.await, "a room");
    let found = rooms(FindRoomsOptions {
        offset: PAST,
        ..FindRoomsOptions::default()
    });
    assert_refused("find_rooms offset", PAST, found.await, "a room");
    let options = FindRoomIdsByChannelOptions {
        limit: usize::try_from(PAST).unwrap(),
        ..FindRoomIdsByChannelOptions::default()
    };
    let found = store
        .find_room_ids_by_channel(&ChannelId::new("sms").unwrap(), options)
        .await;
    assert_refused("find_room_ids_by_channel limit", PAST, found, "a room");
    for (read, options) in [
        (
            "list_events limit",
            ListEventsOptions {
                limit: PAST,
                ..ListEventsOptions::default()
            },
        ),
        (
            "list_events offset",
            ListEventsOptions {
                offset: PAST,
                ..ListEventsOptions::default()
            },
        ),
        (
            "list_events newest first",
            ListEventsOptions {
                limit: PAST,
                newest_first: true,
                ..ListEventsOptions::default()
            },
        ),
        (
            "list_events before it",
            ListEventsOptions {
                before_index: Some(PAST),
                ..ListEventsOptions::default()
            },
        ),
    ] {
        assert_refused(read, PAST, events(options).await, "an event");
    }
    let options = SearchEventsOptions {
        room_id: Some(room.clone()),
        limit: PAST,
    };
    let searched = store.search_events("kept", options).await;
    assert_refused("search_events limit", PAST, searched, "an event");

    let after_a_cursor = events(ListEventsOptions {
        after_index: Some(0),
        offset: PAST,
        ..ListEventsOptions::default()
    });
    assert_eq!(after_a_cursor.await.unwrap(), []);
    assert_eq!(held(&store, &room).await, (vec![kept], -1));
}

/// Python: `test_a_read_bound_past_the_database_s_integer_is_refused`'s rows
/// with a metadata filter and
/// `tests/test_store_room_contract.py::test_a_page_of_rooms_is_the_same_in_every_store`
/// (RMK-2581, roomkit b7d620277): a lookup of rooms by metadata, which the
/// store pages itself, reads its bounds as the same lookup without one reads
/// them in SQL. A limit or an offset past SQLite's integer is refused in the
/// same words, and a page ending past `i64::MAX` holds the same rooms.
#[tokio::test]
async fn a_lookup_by_metadata_pages_as_the_lookup_without_one() {
    let file = TempFile::new("past-integers-metadata");
    let store = SqliteStore::new(SqliteStoreOptions {
        path: file.path().into(),
    });
    let gold: Metadata = serde_json::from_value(json!({"tier": "gold"})).unwrap();
    let rooms: Vec<RoomId> = ["room_1", "room_2", "room_3"]
        .into_iter()
        .map(|id| RoomId::new(id).unwrap())
        .collect();
    for room in &rooms {
        let room = Room {
            metadata: gold.clone(),
            ..Room::new(room.clone())
        };
        store.create_room(room).await.unwrap();
    }
    let page = |filtered: bool, offset: u64, limit: u64| FindRoomsOptions {
        metadata_filter: filtered.then(|| gold.clone()),
        offset,
        limit,
        ..FindRoomsOptions::default()
    };
    let found = |options: FindRoomsOptions| async {
        let rooms = store.find_rooms(options).await?;
        Ok::<_, StoreError>(rooms.into_iter().map(|room| room.id).collect::<Vec<_>>())
    };

    for (offset, limit) in [(PAST, 1), (0, PAST)] {
        let without = found(page(false, offset, limit)).await;
        assert_eq!(without.unwrap_err(), refused("a room"));
        let with = found(page(true, offset, limit)).await;
        assert_refused("find_rooms by metadata", PAST, with, "a room");
    }
    for (offset, limit, expected) in [
        (1 << 62, 1 << 62, vec![]),
        (1, i64::MAX.unsigned_abs(), rooms[1..].to_vec()),
    ] {
        let without = found(page(false, offset, limit)).await.unwrap();
        let with = found(page(true, offset, limit)).await.unwrap();
        assert_eq!(
            (offset, without, with),
            (offset, expected.clone(), expected)
        );
    }
}
