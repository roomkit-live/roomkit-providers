//! What a delete leaves in the file: the bytes are read, as someone holding
//! the disk would read them.

#![expect(clippy::unwrap_used, reason = "a test fails on a broken fixture")]

mod support;

use roomkit::ConversationStore;
use roomkit::model::{ChannelId, ChannelType, EventSource, Room, RoomEvent, RoomId, TextContent};
use roomkit::store::{CommitEventOptions, DeleteEventOptions};
use roomkit_providers_sqlite::{SearchEventsOptions, SqliteStore, SqliteStoreOptions};

use crate::support::TempFile;

/// Written in every message to delete, and nowhere else.
const SECRET: &str = "zanzibar";

fn options(file: &TempFile) -> SqliteStoreOptions {
    SqliteStoreOptions {
        path: file.path().into(),
    }
}

/// How many times the file and its write-ahead log hold the secret.
fn held(file: &TempFile) -> usize {
    ["", "-wal"]
        .into_iter()
        .map(|suffix| {
            let mut path = file.path().as_os_str().to_owned();
            path.push(suffix);
            let bytes = std::fs::read(path).unwrap_or_default();
            bytes
                .windows(SECRET.len())
                .filter(|window| window.eq_ignore_ascii_case(SECRET.as_bytes()))
                .count()
        })
        .sum()
}

/// Commits `count` messages to `room`, the secret in each one if `secret`.
async fn fill(store: &SqliteStore, room: &RoomId, count: usize, secret: bool) -> Vec<RoomEvent> {
    store.create_room(Room::new(room.clone())).await.unwrap();
    let mut events = Vec::new();
    for n in 0..count {
        let word = if secret { SECRET } else { "ordinary" };
        let event = RoomEvent::new(
            room.clone(),
            EventSource::new(ChannelId::new("sms").unwrap(), ChannelType::SMS),
            TextContent::new(format!("{word} message {n} {}", "filler ".repeat(40))),
        );
        let options = CommitEventOptions::default();
        events.push(store.commit_event(room, event, options).await.unwrap());
    }
    events
}

async fn found(store: &SqliteStore, query: &str) -> usize {
    let options = SearchEventsOptions {
        limit: 100,
        ..SearchEventsOptions::default()
    };
    store.search_events(query, options).await.unwrap().len()
}

#[tokio::test]
async fn a_secure_room_delete_leaves_no_text_in_the_file_or_its_log() {
    let file = TempFile::new("secure-room");
    let store = SqliteStore::with_secure_delete(options(&file));
    let [kept, deleted] = ["kept", "deleted"].map(|id| RoomId::new(id).unwrap());
    fill(&store, &kept, 30, false).await;
    fill(&store, &deleted, 30, true).await;
    assert_eq!(found(&store, SECRET).await, 30);
    assert!(held(&file) > 0);

    assert!(store.delete_room(&deleted).await.unwrap());

    assert_eq!(held(&file), 0);
    assert_eq!(found(&store, SECRET).await, 0);
    assert_eq!(found(&store, "ordinary").await, 30);
    store.close().await;
    assert_eq!(held(&file), 0);
}

#[tokio::test]
async fn a_secure_event_delete_erases_that_message_alone() {
    let file = TempFile::new("secure-event");
    let store = SqliteStore::with_secure_delete(options(&file));
    let room = RoomId::new("room").unwrap();
    let secret = fill(&store, &room, 1, true).await.remove(0);
    let other = RoomId::new("other").unwrap();
    fill(&store, &other, 3, false).await;

    store
        .delete_event(&room, &secret.id, DeleteEventOptions::default())
        .await
        .unwrap();

    assert_eq!(held(&file), 0);
    assert_eq!(found(&store, "ordinary").await, 3);
}

/// The log of a process that stopped before it erased its deletes.
#[tokio::test]
async fn opening_securely_empties_the_log_an_earlier_process_left() {
    let file = TempFile::new("secure-open");
    let left = SqliteStore::with_secure_delete(options(&file));
    let room = RoomId::new("room").unwrap();
    fill(&left, &room, 5, true).await;
    let mut log = file.path().as_os_str().to_owned();
    log.push("-wal");
    assert!(std::fs::metadata(&log).unwrap().len() > 0);

    let store = SqliteStore::with_secure_delete(options(&file));
    assert_eq!(found(&store, SECRET).await, 5);

    assert_eq!(std::fs::metadata(&log).unwrap().len(), 0);
}

/// A reader closing after the writer left the log, and all it held, beside
/// the file.
#[tokio::test]
async fn a_close_leaves_no_log_once_the_store_was_read() {
    let file = TempFile::new("closed-log");
    let store = SqliteStore::new(options(&file));
    let room = RoomId::new("room").unwrap();
    fill(&store, &room, 5, false).await;
    assert_eq!(found(&store, "ordinary").await, 5);

    store.close().await;

    let mut log = file.path().as_os_str().to_owned();
    log.push("-wal");
    assert!(!std::fs::exists(log).unwrap());
}
