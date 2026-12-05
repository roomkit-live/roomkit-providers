//! A change right behind its message, on a SQLite-backed kit, is handed
//! the platform's ids the message's delivery left.
#![expect(clippy::unwrap_used, reason = "a test fails on a broken fixture")]

#[path = "support/change_behind.rs"]
mod change_behind;
mod support;

use roomkit_providers_sqlite::{SqliteStore, SqliteStoreOptions};

#[tokio::test]
async fn a_change_right_behind_its_message_reads_its_ids_on_sqlite() {
    let file = support::TempFile::new("change-behind");
    let store = SqliteStore::new(SqliteStoreOptions {
        path: file.path().into(),
    });
    change_behind::exercise(store).await;
}
