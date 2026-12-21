//! Voice delivery owners and receipts across independent connections.

#![expect(clippy::unwrap_used, reason = "a test fails on a broken fixture")]

#[path = "../../../tests/rust/voice_deliveries.rs"]
mod contract;
mod support;

#[tokio::test]
async fn voice_delivery_reservations() {
    if support::dsn().is_none() {
        return;
    }
    let schema = support::TempSchema::new().await;
    let first = schema.initialized_store().await;
    let second = schema.initialized_store().await;
    Box::pin(contract::check(first, second)).await;
}
