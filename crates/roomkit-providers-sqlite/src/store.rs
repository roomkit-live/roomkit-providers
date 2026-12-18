//! [`SqliteStore`], the [`roomkit::ConversationStore`] over a SQLite file.

use std::path::{Component, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use roomkit::StoreError;
use roomkit::model::RoomEvent;
use tokio::sync::OnceCell;

use crate::connection::{CLOSED, Database};
use crate::options::{SearchEventsOptions, SqliteStoreOptions};
use crate::search;

mod conversation;

/// A conversation store in a SQLite file, on the Python implementation's
/// schema (see the [crate] documentation): Python's `SQLiteStore`.
///
/// Every read returns copies and every write copies in (RFC §14.4). Each
/// method that writes is one transaction: a commit's event, its room's
/// counters and its target are written together or not at all (RFC
/// §14.3). Its clones share the file.
#[derive(Debug, Clone)]
pub struct SqliteStore {
    file: Arc<File>,
}

/// The store's file, opened at its first operation.
#[derive(Debug)]
struct File {
    path: PathBuf,
    secure_delete: bool,
    database: OnceCell<Database>,
    closed: AtomicBool,
}

impl SqliteStore {
    /// The store of the file `options.path`, which it opens at its first
    /// operation, as Python's store does: no I/O happens here. The file is
    /// created at schema version 14, as the Python implementation creates
    /// it, when it does not exist or holds no schema, and its directory
    /// when it is missing. A leading `~` reads as the home directory.
    ///
    /// The first operation fails [`StoreError::Unavailable`] when the file
    /// cannot be opened: its cause is a [`SqliteSchemaError`](crate::SqliteSchemaError)
    /// for a file of another schema version but 12 or 13, which it migrates as
    /// Python does, left as it is, else what
    /// failed (SQLite's error, through the source chain). The next
    /// operation tries again.
    pub fn new(options: SqliteStoreOptions) -> Self {
        Self::on(options, false)
    }

    /// The store [`Self::new`] gives, which also erases what it deletes: once
    /// [`delete_room`](roomkit::ConversationStore::delete_room) or
    /// [`delete_event`](roomkit::ConversationStore::delete_event) returns, neither the
    /// file nor its write-ahead log holds the text. Without it SQLite only
    /// marks the space free, and the text stays readable in the file until
    /// something else is written there.
    ///
    /// Each delete then merges the full-text index and empties the log, which
    /// takes longer the more the file holds. What was deleted before the file
    /// was opened this way, a message's text before an edit, and the copies a
    /// disk or a backup keeps are not erased. The file's format is unchanged.
    ///
    /// A log that cannot be emptied, another process reading the file, is
    /// warned of on the `roomkit.store.sqlite` target, and emptied by the next
    /// delete, the close or the next open.
    pub fn with_secure_delete(options: SqliteStoreOptions) -> Self {
        Self::on(options, true)
    }

    fn on(options: SqliteStoreOptions, secure_delete: bool) -> Self {
        Self {
            file: Arc::new(File {
                path: home_expanded(options.path),
                secure_delete,
                database: OnceCell::new(),
                closed: AtomicBool::new(false),
            }),
        }
    }

    /// The events whose text holds every word of `query`, the most
    /// relevant first (SQLite's full-text index): Python's
    /// `search_events(query, *, room_id=None, limit=20)`, an extra of this
    /// store, no part of [`roomkit::ConversationStore`]. `query` is free text, read
    /// as its words, so a user's input is passed as it is. A row the room
    /// refused is not served, as a default timeline read does not serve it
    /// (RFC §14.1), nor a message an accepted delete marked (RFC §10.3).
    ///
    /// # Errors
    ///
    /// Fails [`StoreError::Unavailable`] when the file cannot be read.
    pub async fn search_events(
        &self,
        query: &str,
        options: SearchEventsOptions,
    ) -> Result<Vec<RoomEvent>, StoreError> {
        let query = query.to_owned();
        self.database()
            .await?
            .read(move |connection| {
                search::search(connection, &query, options.room_id.as_ref(), options.limit)
            })
            .await
    }

    /// The file's connection, opened at the first operation that asks.
    async fn database(&self) -> Result<&Database, StoreError> {
        if self.file.closed.load(Ordering::Acquire) {
            return Err(StoreError::unavailable(CLOSED));
        }
        let database = self
            .file
            .database
            .get_or_try_init(|| Database::open(self.file.path.clone(), self.file.secure_delete))
            .await?;
        // A close that came while the file opened did not see it open.
        if self.file.closed.load(Ordering::Acquire) {
            database.close().await;
            return Err(StoreError::unavailable(CLOSED));
        }
        Ok(database)
    }
}

/// `path`, its leading `~` read as the home directory, as Python's
/// `expanduser` reads it; as it is without a home directory to read.
fn home_expanded(path: PathBuf) -> PathBuf {
    let mut components = path.components();
    let Some(Component::Normal(first)) = components.next() else {
        return path;
    };
    if first != "~" {
        return path;
    }
    match std::env::home_dir() {
        Some(home) => home.join(components.as_path()),
        None => path,
    }
}

impl SqliteStore {
    async fn close_file(&self) {
        if self.file.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(database) = self.file.database.get() {
            database.close().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leading_tilde_reads_as_the_home_directory() {
        let home = std::env::home_dir().unwrap_or_default();
        assert_eq!(home_expanded("~/rooms.db".into()), home.join("rooms.db"));
        assert_eq!(home_expanded("~".into()), home);
        for kept in ["rooms.db", "a/~/rooms.db", "/~/rooms.db", "~user/rooms.db"] {
            assert_eq!(home_expanded(kept.into()), PathBuf::from(kept), "{kept}");
        }
    }
}
