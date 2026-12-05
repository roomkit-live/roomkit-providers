//! A change right behind its message, on a PostgreSQL-backed kit, is handed
//! the platform's ids the message's delivery left.
#![expect(clippy::unwrap_used, reason = "a test fails on a broken fixture")]

#[path = "support/change_behind.rs"]
mod change_behind;
mod support;

#[tokio::test]
async fn a_change_right_behind_its_message_reads_its_ids_on_postgres() {
    if support::dsn().is_none() {
        return;
    }
    let schema = support::TempSchema::new().await;
    let store = schema.initialized_store().await;
    change_behind::exercise(store).await;
}
