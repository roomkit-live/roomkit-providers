//! Redis integration through the kit's delivery, realtime and status contracts.

use std::sync::Arc;
use std::time::Duration;

use roomkit::orchestration::backend::{RecentOptions, StatusBackend};
use roomkit::orchestration::{StatusCallback, StatusEntry, StatusLevel};
use roomkit::realtime::{EphemeralEvent, EphemeralEventType, RealtimeBackend};
use roomkit::{
    DeliveryBackend, DeliveryItem, DequeueOptions, GetDeadLetterItemsOptions, NackOptions,
};
use roomkit_providers_redis::{
    RedisDeliveryBackend, RedisDeliveryBackendOptions, RedisRealtimeBackend,
    RedisRealtimeBackendOptions, RedisStatusBackend, RedisStatusBackendOptions,
};
use tokio::sync::mpsc;
use tokio::time::timeout;

use super::support;

const WAIT: Duration = Duration::from_secs(3);

#[tokio::test]
async fn status_history_is_filtered_before_limiting_and_the_first_event_is_observed() {
    let Some(url) = support::server("status history") else {
        return;
    };
    let key_prefix = support::prefix("status");
    let history = format!("{key_prefix}:entries");
    let options = RedisStatusBackendOptions {
        key_prefix,
        max_entries: 3,
    };
    let publisher = RedisStatusBackend::new(Some(&url), options.clone()).unwrap();
    let receiver = RedisStatusBackend::new(Some(&url), options).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let callback: StatusCallback = Arc::new(move |entry| {
        tx.send(entry).unwrap();
        Box::pin(async {})
    });
    receiver.subscribe(Arc::clone(&callback)).await.unwrap();
    let entry = StatusEntry::new("now", "agent", "first", StatusLevel::Ok);
    publisher.publish(entry.clone()).await.unwrap();
    assert_eq!(timeout(WAIT, rx.recv()).await.unwrap(), Some(entry.clone()));
    receiver.unsubscribe(callback).await;
    redis::cmd("LPUSH")
        .arg(history)
        .arg("invalid")
        .query_async::<()>(&mut support::connection(&url).await)
        .await
        .unwrap();
    publisher
        .publish(StatusEntry::new(
            "later",
            "other",
            "next",
            StatusLevel::Info,
        ))
        .await
        .unwrap();
    let options = RecentOptions {
        agent_id: Some("agent".into()),
        status: None,
    };
    assert_eq!(receiver.recent(1, options).await.unwrap(), vec![entry]);
    assert_eq!(timeout(WAIT, rx.recv()).await.unwrap(), None);
    receiver.close().await;
    publisher.close().await;
}

#[tokio::test]
async fn realtime_separates_channels_and_removes_only_the_requested_subscription() {
    let Some(url) = support::server("realtime events") else {
        return;
    };
    let options = RedisRealtimeBackendOptions {
        channel_prefix: support::prefix("realtime"),
        ..Default::default()
    };
    let writer = RedisRealtimeBackend::new(Some(&url), options.clone()).unwrap();
    let reader = RedisRealtimeBackend::new(Some(&url), options).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sub = |channel: &'static str| {
        let tx = tx.clone();
        reader.subscribe(
            channel,
            Arc::new(move |event| {
                tx.send((channel, event)).unwrap();
                Box::pin(async {})
            }),
        )
    };
    let first = sub("one").await.unwrap();
    let second = sub("two").await.unwrap();
    assert_eq!(reader.subscription_count(), 2);
    let msg = EphemeralEvent::new(
        "r".parse().unwrap(),
        EphemeralEventType::TypingStart,
        "user",
    );
    writer.publish("two", msg.clone()).await.unwrap();
    assert_eq!(
        timeout(WAIT, rx.recv()).await.unwrap(),
        Some(("two", msg.clone()))
    );
    assert!(reader.unsubscribe(&second).await);
    assert!(!reader.unsubscribe(&second).await);
    writer.publish("two", msg.clone()).await.unwrap();
    writer.publish("one", msg.clone()).await.unwrap();
    assert_eq!(timeout(WAIT, rx.recv()).await.unwrap(), Some(("one", msg)));
    assert!(reader.unsubscribe(&first).await);
    reader.close().await;
    assert!(sub("one").await.is_err());
    writer.close().await;
}

#[tokio::test]
async fn a_retry_moves_between_workers_and_a_dead_letter_keeps_its_identity() {
    let Some(url) = support::server("delivery retries") else {
        return;
    };
    let options = RedisDeliveryBackendOptions {
        stream_prefix: support::prefix("delivery"),
        retry_delay: Duration::ZERO,
        ..Default::default()
    };
    let first: &dyn DeliveryBackend =
        &RedisDeliveryBackend::new(Some(&url), options.clone()).unwrap();
    let second: &dyn DeliveryBackend = &RedisDeliveryBackend::new(Some(&url), options).unwrap();
    let mut item = DeliveryItem::new("r".parse().unwrap(), "hello");
    item.max_retries = 1;
    let id = item.id.clone();
    first.enqueue(item).await.unwrap();
    let opts = DequeueOptions {
        timeout: Duration::ZERO,
        ..Default::default()
    };
    let batch = second.dequeue("second", opts).await.unwrap();
    assert_eq!(batch[0].id, id);
    second.nack(&id, NackOptions::default()).await.unwrap();
    assert_eq!(first.get_queue_depth().await.unwrap(), 1);
    let next = first.dequeue("first", opts).await.unwrap();
    assert_eq!(next[0].retry_count, 1);
    first.nack(&id, NackOptions::default()).await.unwrap();
    assert_eq!(second.get_queue_depth().await.unwrap(), 0);
    let failed = second
        .get_dead_letter_items(GetDeadLetterItemsOptions::default())
        .await
        .unwrap();
    assert_eq!(failed[0].id, id);
    assert_eq!(failed[0].retry_count, 2);
    first.close().await.unwrap();
    second.close().await.unwrap();
}
