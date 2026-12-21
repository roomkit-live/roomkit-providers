//! The durable store contract in Python's `tests/test_voice_delivery_store.py`.

use std::sync::Arc;

use roomkit::model::{ChannelId, DeliveryOutcome, DeliveryOutcomeStatus, Room, RoomId};
use roomkit::{ConversationStore, StoreError, VoiceDeliveryRecord};
use serde_json::json;
use tokio::sync::Barrier;
use tokio::task::JoinSet;

fn request(room: &RoomId) -> VoiceDeliveryRecord {
    VoiceDeliveryRecord::new(
        room.clone(),
        ChannelId::new("voice").unwrap(),
        "session",
        "event:1",
        "same-content",
    )
}

fn retryable() -> DeliveryOutcome {
    serde_json::from_value(json!({
        "status": "failed",
        "reason": "not_connected",
        "error": {"code": "not_connected", "message": "No send", "retryable": true}
    }))
    .unwrap()
}

async fn race<S: ConversationStore>(
    first: &Arc<S>,
    second: &Arc<S>,
    room: &RoomId,
) -> VoiceDeliveryRecord {
    let mut jobs = JoinSet::new();
    let start = Arc::new(Barrier::new(24));
    for index in 0..24 {
        let store = Arc::clone(if index % 2 == 0 { first } else { second });
        let start = Arc::clone(&start);
        let candidate = request(room);
        jobs.spawn(async move {
            start.wait().await;
            store.claim_voice_delivery(candidate).await.unwrap()
        });
    }
    let winner = jobs.join_next().await.unwrap().unwrap();
    while let Some(other) = jobs.join_next().await {
        assert_eq!(other.unwrap().attempt_id, winner.attempt_id);
    }
    let stored = second
        .get_voice_delivery(room, &winner.key_hash())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.attempt_id, winner.attempt_id);
    assert!(stored.outcome.is_none());
    stored
}

async fn retry<S: ConversationStore>(
    first: &Arc<S>,
    second: &Arc<S>,
    mut original: VoiceDeliveryRecord,
) {
    original.outcome = Some(retryable());
    assert!(
        first
            .complete_voice_delivery(original.clone())
            .await
            .unwrap()
    );
    let mut different = request(&original.room_id);
    different.content_hash = "other".into();
    assert_eq!(
        second.claim_voice_delivery(different).await.unwrap(),
        original
    );

    let next = race(first, second, &original.room_id).await;
    assert_ne!(next.attempt_id, original.attempt_id);
    assert!(!first.complete_voice_delivery(original).await.unwrap());
    let mut sent = next.clone();
    sent.outcome = Some(DeliveryOutcome::new(DeliveryOutcomeStatus::Sent));
    assert!(second.complete_voice_delivery(sent.clone()).await.unwrap());
    assert!(first.complete_voice_delivery(sent.clone()).await.unwrap());
    let mut conflicting = next;
    conflicting.outcome = Some(DeliveryOutcome::new(DeliveryOutcomeStatus::Unknown));
    assert!(!second.complete_voice_delivery(conflicting).await.unwrap());
    assert_eq!(
        first
            .claim_voice_delivery(request(&sent.room_id))
            .await
            .unwrap(),
        sent
    );
}

async fn validate<S: ConversationStore>(store: &S, pending: &VoiceDeliveryRecord) {
    assert!(matches!(
        store.complete_voice_delivery(pending.clone()).await,
        Err(StoreError::Value(_))
    ));
    let mut bad = pending.clone();
    bad.outcome = Some(retryable());
    assert!(matches!(
        store.claim_voice_delivery(bad.clone()).await,
        Err(StoreError::Value(_))
    ));
    bad.outcome.as_mut().unwrap().reason = Some("secret\0".into());
    let error = store.complete_voice_delivery(bad).await.unwrap_err();
    assert!(
        matches!(error, StoreError::Value(ref message) if message.contains("outcome") && !message.contains("secret"))
    );
}

pub(super) async fn check<S: ConversationStore>(first: S, second: S) {
    let (first, second) = (Arc::new(first), Arc::new(second));
    let room = RoomId::new("voice-dedup").unwrap();
    assert!(
        matches!(first.claim_voice_delivery(request(&room)).await, Err(StoreError::Value(message)) if message == "Room does not exist")
    );
    first.create_room(Room::new(room.clone())).await.unwrap();
    let original = race(&first, &second, &room).await;
    validate(&*first, &original).await;
    retry(&first, &second, original.clone()).await;
    let other = RoomId::new("another-room").unwrap();
    first.create_room(Room::new(other.clone())).await.unwrap();
    assert!(
        second
            .get_voice_delivery(&other, &original.key_hash())
            .await
            .unwrap()
            .is_none()
    );
    let mut uncertain = second.claim_voice_delivery(request(&other)).await.unwrap();
    uncertain.outcome = Some(DeliveryOutcome::new(DeliveryOutcomeStatus::Unknown));
    assert!(
        first
            .complete_voice_delivery(uncertain.clone())
            .await
            .unwrap()
    );
    first.delete_room(&room).await.unwrap();
    assert!(
        second
            .get_voice_delivery(&room, &original.key_hash())
            .await
            .unwrap()
            .is_none()
    );
    let missing = VoiceDeliveryRecord {
        room_id: room,
        ..uncertain.clone()
    };
    assert!(!second.complete_voice_delivery(missing).await.unwrap());
    assert_eq!(
        first.claim_voice_delivery(request(&other)).await.unwrap(),
        uncertain
    );
    first.close().await;
    second.close().await;
}
