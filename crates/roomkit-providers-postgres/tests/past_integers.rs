//! Python: `tests/test_store_binding_contract.py::test_an_index_past_the_database_s_integer_is_refused`
//! and `test_a_read_bound_past_the_database_s_integer_is_refused` (RMK-2578),
//! on a real database. A cursor or a delivery index past the `INTEGER`
//! column's 32 bits, and a limit or an offset past the 64 bits of `LIMIT` and
//! `OFFSET`, are refused as Python's `PostgresStore` refuses the argument
//! asyncpg's client cannot encode: the stores' `ValueError` naming the record
//! and SQLSTATE 22000, never the value, nothing written. Each test skips
//! itself without `POSTGRES_DSN`.

#![expect(clippy::unwrap_used, reason = "a test fails on a broken fixture")]

mod support;

use std::error::Error as _;

use pretty_assertions::assert_eq;
use roomkit::model::{ChannelId, ChannelType, EventSource, Room, RoomEvent, RoomId, TextContent};
use roomkit::store::{
    AdvanceDeliveredIndexOptions, FindRoomIdsByChannelOptions, FindRoomsOptions, ListEventsOptions,
    ListRoomsOptions,
};
use roomkit::{ConversationStore, StoreError};
use roomkit_providers_postgres::PostgresStore;
use serde_json::json;

use crate::support::{TempSchema, dsn, full_text};

/// An index or a cursor past the column's 32 bits.
const PAST_THE_COLUMN: u64 = (1 << 31) + 4242;

/// A limit or an offset past the 64 bits of `LIMIT` and `OFFSET`.
const PAST_64_BITS: u64 = (1 << 63) + 4242;

/// Python's words for a value of `what` asyncpg's client cannot encode.
fn refused(what: &str) -> StoreError {
    StoreError::Value(format!("{what} holds a value the database refuses (22000)"))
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
    let shown = format!("{} {error:?}", full_text(&error));
    assert!(!shown.contains(&value.to_string()), "{door}: {shown}");
    assert!(error.source().is_none(), "{door}: {error:?}");
    assert_eq!((door, value, error), (door, value, refused(what)));
}

/// A store on a schema of its own with the room `r1` and an event in it, or
/// `None` without `POSTGRES_DSN`.
async fn store() -> Option<(TempSchema, PostgresStore, RoomId, RoomEvent)> {
    dsn()?;
    let schema = TempSchema::new().await;
    let store = schema.initialized_store().await;
    let room = RoomId::new("r1").unwrap();
    store.create_room(Room::new(room.clone())).await.unwrap();
    let event = RoomEvent::new(
        room.clone(),
        EventSource::new(ChannelId::new("ch1").unwrap(), ChannelType::SMS),
        TextContent::new("kept"),
    );
    let kept = store.add_event_auto_index(&room, event).await.unwrap();
    Some((schema, store, room, kept))
}

/// What the room holds: its events, as stored, and its delivery cursor.
async fn held(store: &PostgresStore, room: &RoomId) -> (Vec<RoomEvent>, i64) {
    let events = store
        .list_events(room, ListEventsOptions::default())
        .await
        .unwrap();
    (events, store.get_delivered_index(room).await.unwrap())
}

/// Python's `PostgresStore`, probed on the RMK-2578 fix: a delivery index
/// past the column is refused naming the room, a cursor past it naming the
/// event, at 2^31 + 4242 as at 2^63 + 4242; the cursor stays where it was.
#[tokio::test]
async fn an_index_past_the_column_is_refused_as_python_refuses_it() {
    let Some((_schema, store, room, kept)) = store().await else {
        return;
    };

    for index in [PAST_THE_COLUMN, PAST_64_BITS] {
        for force in [true, false] {
            let options = AdvanceDeliveredIndexOptions { force };
            let advanced = store.advance_delivered_index(&room, index, options).await;
            assert_refused("advance_delivered_index", index, advanced, "a room");
        }
        let after = ListEventsOptions {
            after_index: Some(index),
            ..ListEventsOptions::default()
        };
        let read = store.list_events(&room, after).await;
        assert_refused("list_events after it", index, read, "an event");
        let before = ListEventsOptions {
            before_index: Some(index),
            ..ListEventsOptions::default()
        };
        let read = store.list_events(&room, before).await;
        assert_refused("list_events before it", index, read, "an event");
    }

    assert_eq!(held(&store, &room).await, (vec![kept], -1));
}

/// Python's `PostgresStore`, probed on the RMK-2578 fix: a limit or an
/// offset past 64 bits of a read of rooms is refused naming the room, one by
/// metadata as any other. One past the column's 32 bits pages as any other.
#[tokio::test]
async fn a_room_read_bound_past_64_bits_is_refused_as_python_refuses_it() {
    let Some((_schema, store, _room, _kept)) = store().await else {
        return;
    };
    let rooms = |options: FindRoomsOptions| store.find_rooms(options);
    let channel = ChannelId::new("ch1").unwrap();
    let by_channel = |limit: u64| {
        let options = FindRoomIdsByChannelOptions {
            limit: usize::try_from(limit).unwrap(),
            ..FindRoomIdsByChannelOptions::default()
        };
        store.find_room_ids_by_channel(&channel, options)
    };
    let bound = PAST_64_BITS;

    for (read, options) in [
        (
            "list_rooms limit",
            ListRoomsOptions {
                limit: bound,
                ..ListRoomsOptions::default()
            },
        ),
        (
            "list_rooms offset",
            ListRoomsOptions {
                offset: bound,
                ..ListRoomsOptions::default()
            },
        ),
    ] {
        assert_refused(read, bound, store.list_rooms(options).await, "a room");
    }
    for (read, options) in [
        (
            "find_rooms limit",
            FindRoomsOptions {
                limit: bound,
                ..FindRoomsOptions::default()
            },
        ),
        (
            "find_rooms offset",
            FindRoomsOptions {
                offset: bound,
                ..FindRoomsOptions::default()
            },
        ),
        (
            "find_rooms by metadata",
            FindRoomsOptions {
                metadata_filter: Some(serde_json::from_value(json!({"tier": "gold"})).unwrap()),
                limit: bound,
                ..FindRoomsOptions::default()
            },
        ),
    ] {
        assert_refused(read, bound, rooms(options).await, "a room");
    }
    let found = by_channel(bound).await;
    assert_refused("find_room_ids_by_channel limit", bound, found, "a room");

    let within = ListRoomsOptions {
        limit: PAST_THE_COLUMN,
        ..ListRoomsOptions::default()
    };
    assert_eq!(
        (
            store.list_rooms(within).await.unwrap().len(),
            by_channel(PAST_THE_COLUMN).await.unwrap(),
        ),
        (1, vec![])
    );
}

/// Python's `PostgresStore`, probed on the RMK-2578 fix: a limit or an
/// offset past 64 bits of a page of events is refused naming the event. One
/// past the column's 32 bits pages as any other, and a page after a cursor
/// binds no offset.
#[tokio::test]
async fn an_event_read_bound_past_64_bits_is_refused_as_python_refuses_it() {
    let Some((_schema, store, room, kept)) = store().await else {
        return;
    };
    let events = |options: ListEventsOptions| store.list_events(&room, options);
    let bound = PAST_64_BITS;

    for (read, options) in [
        (
            "list_events limit",
            ListEventsOptions {
                limit: bound,
                ..ListEventsOptions::default()
            },
        ),
        (
            "list_events offset",
            ListEventsOptions {
                offset: bound,
                ..ListEventsOptions::default()
            },
        ),
        (
            "list_events newest first",
            ListEventsOptions {
                limit: bound,
                newest_first: true,
                ..ListEventsOptions::default()
            },
        ),
    ] {
        assert_refused(read, bound, events(options).await, "an event");
    }

    let paged = events(ListEventsOptions {
        limit: PAST_THE_COLUMN,
        ..ListEventsOptions::default()
    });
    let after_a_cursor = events(ListEventsOptions {
        after_index: Some(0),
        offset: bound,
        ..ListEventsOptions::default()
    });
    assert_eq!(
        (paged.await.unwrap(), after_a_cursor.await.unwrap()),
        (vec![kept], vec![])
    );
}
