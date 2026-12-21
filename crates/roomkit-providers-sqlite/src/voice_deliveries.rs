//! Durable reservations for keyed model deliveries (RFC §22.1).
//! Both writes hold the store's immediate transaction across the read and write.

use roomkit::model::RoomId;
use roomkit::{StoreError, VoiceDeliveryRecord};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::error::Failure;
use crate::records::{self, Kind};
use crate::rooms;

fn data(connection: &Connection, room: &RoomId, key: &str) -> Result<Option<String>, Failure> {
    Ok(connection
        .query_row(
            "SELECT data FROM voice_deliveries WHERE room_id = ? AND key_hash = ?",
            params![room.as_str(), key],
            |row| row.get(0),
        )
        .optional()?)
}

pub(crate) fn get(
    connection: &Connection,
    room: &RoomId,
    key: &str,
) -> Result<Option<VoiceDeliveryRecord>, Failure> {
    data(connection, room, key)?
        .as_deref()
        .map(records::read)
        .transpose()
}

pub(crate) fn claim(
    transaction: &Transaction<'_>,
    record: VoiceDeliveryRecord,
) -> Result<VoiceDeliveryRecord, Failure> {
    if !rooms::exists(transaction, &record.room_id)? {
        return Err(StoreError::Value("Room does not exist".into()).into());
    }
    let key = record.key_hash();
    let stored = data(transaction, &record.room_id, &key)?;
    if let Some(data) = &stored {
        let current: VoiceDeliveryRecord = records::read(data)?;
        if !current.retryable() || current.content_hash != record.content_hash {
            return Ok(current);
        }
    }
    let data = records::written(&record, Kind::VoiceDelivery, stored.as_deref())?;
    transaction.execute(
        "INSERT INTO voice_deliveries(room_id, key_hash, data) VALUES (?, ?, ?) \
         ON CONFLICT(room_id, key_hash) DO UPDATE SET data = excluded.data",
        params![record.room_id.as_str(), key, data],
    )?;
    Ok(record)
}

pub(crate) fn complete(
    transaction: &Transaction<'_>,
    record: VoiceDeliveryRecord,
) -> Result<bool, Failure> {
    let key = record.key_hash();
    let Some(stored) = data(transaction, &record.room_id, &key)? else {
        return Ok(false);
    };
    let mut current: VoiceDeliveryRecord = records::read(&stored)?;
    if current.attempt_id != record.attempt_id {
        return Ok(false);
    }
    if current.outcome.is_some() {
        return Ok(current.outcome == record.outcome);
    }
    current.outcome = record.outcome;
    let data = records::written(&current, Kind::VoiceDelivery, Some(&stored))?;
    Ok(transaction.execute(
        "UPDATE voice_deliveries SET data = ? WHERE room_id = ? AND key_hash = ?",
        params![data, record.room_id.as_str(), key],
    )? == 1)
}
