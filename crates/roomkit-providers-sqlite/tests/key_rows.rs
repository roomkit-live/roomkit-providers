//! Python: `tests/test_store_binding_contract.py::test_a_rewrite_to_a_free_key_moves_the_event_s_key`
//! (RMK-2551): a rewrite that gives its event another key frees the old one in
//! the key table Python's store reads. This store reads the events
//! themselves, so the test reads the file.

#![expect(clippy::unwrap_used, reason = "a test fails on a broken fixture")]

mod support;

use roomkit::model::{ChannelId, ChannelType, EventSource, Room, RoomEvent, RoomId, TextContent};
use roomkit::store::CommitEventOptions;
use roomkit::{ConversationStore, StoreError};
use roomkit_providers_sqlite::{SqliteStore, SqliteStoreOptions};
use rusqlite::Connection;

use crate::support::TempFile;

/// The keys the file's key table holds for the room, in order.
fn keys(file: &TempFile) -> Vec<String> {
    let connection = Connection::open(file.path()).unwrap();
    let mut statement = connection
        .prepare("SELECT key FROM idempotency WHERE room_id = 'room_1' ORDER BY key")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// RFC §13.4: the key a rewrite moves its event off is free again in what
/// Python reads, so that a Python process reading the file never takes a new
/// message under it for a repeat; the new key is held there.
#[tokio::test]
async fn a_rewrite_to_another_key_frees_the_old_one_in_the_key_table() {
    let file = TempFile::new("key-rows");
    let store = SqliteStore::new(SqliteStoreOptions {
        path: file.path().into(),
    });
    let room = RoomId::new("room_1").unwrap();
    store.create_room(Room::new(room.clone())).await.unwrap();
    let mut event = RoomEvent::new(
        room.clone(),
        EventSource::new(ChannelId::new("sms").unwrap(), ChannelType::SMS),
        TextContent::new("hi"),
    );
    event.idempotency_key = Some("k1".to_owned());
    let committed = store
        .commit_event(&room, event, CommitEventOptions::default())
        .await
        .unwrap();
    let before = keys(&file);

    store
        .update_event(RoomEvent {
            idempotency_key: Some("k2".to_owned()),
            ..committed
        })
        .await
        .unwrap();

    assert_eq!(
        (before, keys(&file)),
        (vec!["k1".to_owned()], vec!["k2".to_owned()])
    );
}

/// Python: `test_a_held_id_is_the_driver_s_refusal_whatever_the_index_order`
/// and `test_a_key_its_channel_holds_refuses_another_event` (RFC §13.4,
/// §14.3), as roomkit-providers-postgres's twin: a second write of a stored
/// event stays the driver's refusal of its id, under its own key, under the
/// key and at the index another event holds, or with no key; another event
/// under the key is a taken key.
#[tokio::test]
async fn a_held_id_is_the_driver_s_refusal() {
    let file = TempFile::new("held-ids");
    let store = SqliteStore::new(SqliteStoreOptions {
        path: file.path().into(),
    });
    let room = RoomId::new("room_1").unwrap();
    store.create_room(Room::new(room.clone())).await.unwrap();
    let event = |body: &str, key: Option<&str>| {
        let mut event = RoomEvent::new(
            room.clone(),
            EventSource::new(ChannelId::new("sms").unwrap(), ChannelType::SMS),
            TextContent::new(body),
        );
        event.idempotency_key = key.map(str::to_owned);
        event
    };
    let commit = |event: RoomEvent| store.commit_event(&room, event, CommitEventOptions::default());
    let held = commit(event("x", Some("k"))).await.unwrap();
    let unkeyed = commit(event("z", None)).await.unwrap();

    let second = [
        commit(held.clone()).await,
        store
            .add_event(RoomEvent {
                index: 99,
                ..held.clone()
            })
            .await,
        store.add_event_auto_index(&room, held.clone()).await,
        commit(RoomEvent {
            idempotency_key: Some("k".to_owned()),
            ..unkeyed.clone()
        })
        .await,
        store
            .add_event(RoomEvent {
                index: held.index,
                idempotency_key: Some("k".to_owned()),
                ..unkeyed.clone()
            })
            .await,
        store
            .add_event(RoomEvent {
                index: 99,
                idempotency_key: Some("k".to_owned()),
                ..unkeyed.clone()
            })
            .await,
        store
            .add_event(RoomEvent {
                index: 99,
                ..unkeyed.clone()
            })
            .await,
    ];
    for (case, refused) in second.iter().enumerate() {
        assert!(
            matches!(refused, Err(StoreError::Unavailable(_))),
            "{case}: {refused:?}"
        );
    }
    let taken = [
        commit(event("y", Some("k"))).await,
        store
            .add_event(RoomEvent {
                index: 99,
                ..event("y", Some("k"))
            })
            .await,
        store
            .add_event_auto_index(&room, event("y", Some("k")))
            .await,
    ];
    for (case, refused) in taken.iter().enumerate() {
        assert!(
            matches!(refused, Err(StoreError::IdempotencyKeyTaken { .. })),
            "{case}: {refused:?}"
        );
    }
    let stored = store
        .list_events(&room, roomkit::store::ListEventsOptions::default())
        .await
        .unwrap();
    assert_eq!(
        stored.into_iter().map(|event| event.id).collect::<Vec<_>>(),
        vec![held.id, unkeyed.id]
    );
}
