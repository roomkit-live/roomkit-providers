//! Python: `tests/test_store_binding_contract.py::test_a_rewrite_to_a_free_key_moves_the_event_s_key`
//! (RMK-2551): a rewrite that gives its event another key frees the old one in
//! the key table Python's store reads. This store reads the events
//! themselves, so the test reads the file.

#![expect(clippy::unwrap_used, reason = "a test fails on a broken fixture")]

mod support;

use roomkit::ConversationStore;
use roomkit::model::{ChannelId, ChannelType, EventSource, Room, RoomEvent, RoomId, TextContent};
use roomkit::store::CommitEventOptions;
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
