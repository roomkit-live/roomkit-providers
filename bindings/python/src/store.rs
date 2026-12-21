//! Adapt the SDK's store operations to the native conversation store.
//! The provider owns its connections and performs all database work.

use std::path::PathBuf;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use roomkit::StoreError;
use roomkit_providers_sqlite::{
    SearchEventsOptions, SqliteSchemaError, SqliteStore, SqliteStoreOptions,
};
use serde::Serialize;

use crate::fork::{self, Kept};
use crate::runtime;

mod conversation;
mod filters;
mod warnings;

#[pyclass(frozen, name = "_SQLiteStore", module = "roomkit_providers._native")]
pub(super) struct PythonSqlite(Kept<SqliteStore>);

#[pymethods]
impl PythonSqlite {
    #[new]
    fn new(path: PathBuf) -> PyResult<Self> {
        fork::ensure_unforked()?;
        fork::mark_started();
        Ok(Self(Kept::new(SqliteStore::new(SqliteStoreOptions {
            path,
        }))))
    }

    fn call<'py>(
        &self,
        py: Python<'py>,
        method: String,
        args: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        fork::ensure_unforked()?;
        let store = self
            .0
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("SQLiteStore is closed"))?;
        runtime::call(py, "SQLiteStore", async move {
            let result = match method.as_str() {
                "search_events" => search(&store, &args).await,
                "resolve_identity" => {
                    let call = Box::pin(conversation::execute(&store, &method, &args));
                    let (resolved, warning) = warnings::lookup(call).await;
                    if let (Ok(_), Some(id)) = (&resolved, warning) {
                        return Ok(("unreadable_identity", id));
                    }
                    resolved
                }
                _ => conversation::execute(&store, &method, &args).await,
            };
            Ok(match result {
                Ok(data) => ("", data),
                Err(error) => refusal(&error),
            })
        })
    }
}

async fn search(store: &SqliteStore, args: &str) -> Result<String, StoreError> {
    let (query, room_id, limit): (String, _, _) = read(args)?;
    let options = SearchEventsOptions { room_id, limit };
    write(&store.search_events(&query, options).await?)
}

// Do not echo a rejected payload or a database error across the boundary.
fn read<'a, T: serde::Deserialize<'a>>(args: &'a str) -> Result<T, StoreError> {
    serde_json::from_str(args).map_err(|_| StoreError::Value("Invalid store arguments".into()))
}

fn write(value: &impl Serialize) -> Result<String, StoreError> {
    serde_json::to_string(value).map_err(StoreError::unavailable)
}

fn refusal(error: &StoreError) -> (&'static str, String) {
    let kind = match error {
        StoreError::RoomAlreadyExists(id) => {
            return ("room_exists", format!("Room {id} already exists"));
        }
        StoreError::RoomNotFound(id) => return ("room_missing", id.to_string()),
        StoreError::ParticipantExists { .. } => "participant_exists",
        StoreError::ParticipantNotFound { .. } => "participant_missing",
        StoreError::IdentityNotFound(id) => {
            return ("identity_missing", format!("Identity {id} not found"));
        }
        StoreError::AddressLinked { .. } => "address_linked",
        StoreError::EventNotFound(id) => return ("event_missing", id.to_string()),
        StoreError::TaskNotFound(id) => return ("task_missing", id.to_string()),
        StoreError::IdempotencyKeyTaken {
            room_id,
            channel_id,
            key,
        } => {
            return (
                "key_taken",
                format!(
                    "Idempotency key '{key}' of channel {channel_id} is taken in room {room_id}"
                ),
            );
        }
        StoreError::EventIndexTaken { room_id, index } => {
            return (
                "index_taken",
                format!("Index {index} of room {room_id} is held by another event"),
            );
        }
        StoreError::Value(message) => return ("value", message.clone()),
        StoreError::VoiceDeliveryUnsupported => "unsupported",
        StoreError::Unavailable(cause) => {
            if let Some(schema) = cause.downcast_ref::<SqliteSchemaError>() {
                return ("schema", schema.to_string());
            }
            if let Some(database) = cause.downcast_ref::<rusqlite::Error>() {
                if database.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                    return ("integrity", "SQLite constraint violation".into());
                }
                if let Some(code) = database.sqlite_error_code() {
                    return (
                        "unavailable",
                        format!("SQLite store unavailable ({code:?})"),
                    );
                }
            }
            if cause.to_string() == "an instant is out of range" {
                return ("overflow", "Stored timestamp is out of range".into());
            }
            if cause.to_string() == "SQLiteStore is closed" {
                return ("unavailable", "SQLiteStore is closed".into());
            }
            return ("unavailable", "SQLite store unavailable".into());
        }
        _ => return ("unavailable", "Store operation failed".into()),
    };
    (kind, error.to_string())
}
