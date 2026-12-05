//! A value the database refuses in a write, on a real database: Python's
//! `tests/test_store_postgres.py::test_a_value_the_driver_refuses_in_an_event_write_is_never_shown`
//! (RMK-2543, RMK-2565). Postgres refuses a NUL in a JSON text (22P05), its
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
    ChannelId, ChannelType, EventId, EventSource, Metadata, Room, RoomEvent, RoomId, TextContent,
};
use roomkit::store::{CommitEventOptions, ListEventsOptions};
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

fn event() -> RoomEvent {
    RoomEvent::new(
        room_id(),
        EventSource::new(ChannelId::new("ch1").unwrap(), ChannelType::SMS),
        TextContent::new("hello"),
    )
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

/// Python: `test_a_value_the_driver_refuses_in_an_event_write_is_never_shown`
/// (RMK-2543): each event write the database refuses a value of (the insert of
/// an add and of a commit, a rewrite, its reads of the row and of a held key,
/// a delivery record) is refused naming the event and the SQLSTATE; nothing
/// is written.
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
    let (logs, capture) = Warnings::capture();
    let in_json = "an event holds a value the database refuses (22P05)";
    let in_text = "an event holds a value the database refuses (22021)";

    let mut payload = event();
    payload.source.raw_payload = with_nul();
    let refused = store.add_event_auto_index(&room_id(), payload).await;
    assert_withheld("add_event_auto_index", refused, in_json);
    let mut provider_name = event();
    provider_name.source.provider = Some(format!("{SECRET}\0"));
    let refused = store.add_event_auto_index(&room_id(), provider_name).await;
    assert_withheld("add_event_auto_index", refused, in_text);
    let mut indexed = event();
    indexed.index = 5;
    indexed.metadata = with_nul();
    assert_withheld("add_event", store.add_event(indexed).await, in_json);
    let mut committed = event();
    committed.source.raw_payload = with_nul();
    let refused = store
        .commit_event(&room_id(), committed, CommitEventOptions::default())
        .await;
    assert_withheld("commit_event", refused, in_json);
    let mut rewritten = kept.clone();
    rewritten.metadata = with_nul();
    assert_withheld("update_event", store.update_event(rewritten).await, in_json);
    let mut keyed = kept.clone();
    keyed.idempotency_key = Some(format!("{SECRET}\0"));
    assert_withheld("update_event", store.update_event(keyed).await, in_text);
    let mut renamed = kept.clone();
    renamed.id = EventId::new(format!("{SECRET}\0")).unwrap();
    assert_withheld("update_event", store.update_event(renamed).await, in_text);
    let results = store
        .record_delivery_results(&room_id(), &kept.id, with_nul())
        .await;
    assert_withheld("record_delivery_results", results, in_json);
    drop(capture);

    assert_eq!(logs.containing(SECRET), Vec::<String>::new());
    let failed: Vec<(String, Option<String>)> = provider
        .spans()
        .into_iter()
        .filter(|span| span.status == "error")
        .map(|span| (span.name, span.error_message))
        .collect();
    let said = |words: &str| Some(words.to_owned());
    assert_eq!(
        failed,
        [
            ("store.add_event_auto_index".to_owned(), said(in_json)),
            ("store.add_event_auto_index".to_owned(), said(in_text)),
            ("store.add_event".to_owned(), said(in_json)),
            ("store.commit_event".to_owned(), said(in_json)),
            ("store.update_event".to_owned(), said(in_json)),
            ("store.update_event".to_owned(), said(in_text)),
            ("store.update_event".to_owned(), said(in_text)),
            ("store.record_delivery_results".to_owned(), said(in_json)),
        ]
    );
    let stored = store
        .list_events(&room_id(), ListEventsOptions::default())
        .await
        .unwrap();
    assert_eq!(stored, [kept]);
}
