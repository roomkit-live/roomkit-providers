//! Voice delivery owners and receipts across independent connections.

#![expect(clippy::unwrap_used, reason = "a test fails on a broken fixture")]

#[path = "../../../tests/rust/voice_deliveries.rs"]
mod contract;
mod support;

use roomkit_providers_sqlite::{SqliteStore, SqliteStoreOptions};

#[tokio::test]
async fn voice_delivery_reservations() {
    let file = support::TempFile::new("voice-deliveries");
    let open = || {
        SqliteStore::new(SqliteStoreOptions {
            path: file.path().into(),
        })
    };
    Box::pin(contract::check(open(), open())).await;
}
