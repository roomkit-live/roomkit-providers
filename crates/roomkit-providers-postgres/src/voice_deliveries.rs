//! Durable reservations for keyed model deliveries (RFC §22.1).

use deadpool_postgres::{GenericClient, Object};
use roomkit::model::RoomId;
use roomkit::{StoreError, VoiceDeliveryRecord};

use crate::error::Failure;
use crate::rows;
use crate::values::{Instant, execute, query_opt};

const SELECT: &str = "SELECT room_id, channel_id, session_id, idempotency_key, content_hash, \
    attempt_id, created_at, outcome FROM voice_deliveries WHERE room_id = $1 AND key_hash = $2";

pub(crate) async fn get<C: GenericClient>(
    client: &C,
    room: &RoomId,
    key: &str,
) -> Result<Option<VoiceDeliveryRecord>, Failure> {
    let row = query_opt(client, SELECT, &[&room.as_str(), &key]).await?;
    row.as_ref().map(rows::voice_delivery).transpose()
}

async fn locked<C: GenericClient>(
    client: &C,
    room: &RoomId,
    key: &str,
) -> Result<Option<VoiceDeliveryRecord>, Failure> {
    let row = query_opt(
        client,
        &format!("{SELECT} FOR UPDATE"),
        &[&room.as_str(), &key],
    )
    .await?;
    row.as_ref().map(rows::voice_delivery).transpose()
}

async fn reserve<C: GenericClient>(
    client: &C,
    record: &VoiceDeliveryRecord,
    key: &str,
) -> Result<(), Failure> {
    // Keep the room alive until commit so a concurrent delete cannot turn
    // the missing-room refusal into a foreign key error.
    let room = record.room_id.as_str();
    if query_opt(
        client,
        "SELECT 1 FROM rooms WHERE id = $1 FOR KEY SHARE",
        &[&room],
    )
    .await?
    .is_none()
    {
        return Err(StoreError::Value("Room does not exist".into()).into());
    }
    execute(
        client,
        "INSERT INTO voice_deliveries \
         (room_id, key_hash, channel_id, session_id, idempotency_key, content_hash, attempt_id, created_at) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT (room_id, key_hash) DO NOTHING",
        &[&room, &key, &record.channel_id.as_str(), &record.session_id, &record.idempotency_key,
          &record.content_hash, &record.attempt_id, &Instant(record.created_at)],
    ).await?;
    Ok(())
}

pub(crate) async fn claim(
    client: &mut Object,
    record: VoiceDeliveryRecord,
) -> Result<VoiceDeliveryRecord, Failure> {
    let tx = client.transaction().await?;
    let key = record.key_hash();
    reserve(&tx, &record, &key).await?;
    let current = locked(&tx, &record.room_id, &key)
        .await?
        .ok_or_else(|| StoreError::unavailable("Voice delivery reservation disappeared"))?;
    if !current.retryable() || current.content_hash != record.content_hash {
        tx.commit().await?;
        return Ok(current);
    }
    execute(
        &tx,
        "UPDATE voice_deliveries SET attempt_id = $3, created_at = $4, outcome = NULL \
         WHERE room_id = $1 AND key_hash = $2",
        &[
            &record.room_id.as_str(),
            &key,
            &record.attempt_id,
            &Instant(record.created_at),
        ],
    )
    .await?;
    tx.commit().await?;
    Ok(record)
}

pub(crate) async fn complete(
    client: &mut Object,
    record: &VoiceDeliveryRecord,
) -> Result<bool, Failure> {
    let tx = client.transaction().await?;
    let key = record.key_hash();
    let Some(current) = locked(&tx, &record.room_id, &key).await? else {
        return Ok(false);
    };
    if current.attempt_id != record.attempt_id {
        return Ok(false);
    }
    if current.outcome.is_some() {
        return Ok(current.outcome == record.outcome);
    }
    let changed = execute(
        &tx,
        "UPDATE voice_deliveries SET outcome = $4::jsonb \
         WHERE room_id = $1 AND key_hash = $2 AND attempt_id = $3 AND outcome IS NULL",
        &[
            &record.room_id.as_str(),
            &key,
            &record.attempt_id,
            &serde_json::to_value(&record.outcome)?,
        ],
    )
    .await?;
    tx.commit().await?;
    Ok(changed == 1)
}
