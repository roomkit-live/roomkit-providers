//! Status bus history and live updates share one JSON representation.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use roomkit::RoomKitError;
use roomkit::orchestration::backend::{RecentOptions, StatusBackend};
use roomkit::orchestration::{
    InMemoryStatusBackend, InMemoryStatusBackendOptions, StatusCallback, StatusEntry,
};
use tokio::sync::Mutex;

use crate::pubsub::Feed;
use crate::server::{Server, failed};

type Answer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Redis keys and retention for the shared status bus.
#[derive(Clone, Debug)]
pub struct RedisStatusBackendOptions {
    /// Prefix shared by the entries list and events channel.
    pub key_prefix: String,
    /// Entries to keep. Zero keeps the entire list, as in Python.
    pub max_entries: usize,
}

impl Default for RedisStatusBackendOptions {
    fn default() -> Self {
        Self {
            key_prefix: "roomkit:status".into(),
            max_entries: 500,
        }
    }
}

/// A shared recent history with best-effort live notifications.
pub struct RedisStatusBackend {
    server: Server,
    feed: Feed,
    local: Mutex<Option<Arc<InMemoryStatusBackend>>>,
    entries: String,
    events: String,
    max: usize,
}

impl std::fmt::Debug for RedisStatusBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisStatusBackend").finish_non_exhaustive()
    }
}

fn decode(data: &[u8]) -> Option<StatusEntry> {
    serde_json::from_slice(data)
        .inspect_err(|_| tracing::warn!("Skipping malformed Redis status entry"))
        .ok()
}

impl RedisStatusBackend {
    /// Configure the backend. Connections open on first use.
    ///
    /// # Errors
    /// Returns a value error for an invalid URL.
    pub fn new(
        url: Option<&str>,
        options: RedisStatusBackendOptions,
    ) -> Result<Self, RoomKitError> {
        let server = Server::new(url)?;
        let local = Arc::new(InMemoryStatusBackend::new(InMemoryStatusBackendOptions {
            max_entries: 1,
            persist_path: None,
        }));
        let target = Arc::downgrade(&local);
        let feed = Feed::new(
            server.client.clone(),
            Arc::new(move |message| {
                let target = target.upgrade();
                Box::pin(async move {
                    if let (Some(local), Some(entry)) =
                        (target, decode(message.get_payload_bytes()))
                    {
                        local.publish(entry).await;
                    }
                })
            }),
        );
        let prefix = options.key_prefix;
        Ok(Self {
            server,
            local: Mutex::new(Some(local)),
            feed,
            entries: format!("{prefix}:entries"),
            events: format!("{prefix}:events"),
            max: options.max_entries,
        })
    }

    /// Store the entry and notify subscribers.
    ///
    /// # Errors
    /// Reports serialization and connection failures.
    pub async fn publish(&self, entry: StatusEntry) -> Result<(), RoomKitError> {
        if self.local.lock().await.is_none() {
            return Ok(());
        }
        let data = serde_json::to_vec(&entry)
            .map_err(|_| RoomKitError::Value("Invalid status entry".into()))?;
        let mut pipeline = redis::pipe();
        pipeline.cmd("LPUSH").arg(&self.entries).arg(&data).ignore();
        if self.max > 0 {
            pipeline
                .cmd("LTRIM")
                .arg(&self.entries)
                .arg(0)
                .arg(self.max - 1)
                .ignore();
        }
        pipeline
            .cmd("PUBLISH")
            .arg(&self.events)
            .arg(data)
            .ignore()
            .query_async(&mut self.server.commands().await?)
            .await
            .map_err(failed)
    }

    /// Filter the history before taking its last n entries, oldest first.
    ///
    /// # Errors
    /// Reports a failed read.
    pub async fn recent(
        &self,
        n: usize,
        options: RecentOptions,
    ) -> Result<Vec<StatusEntry>, RoomKitError> {
        let rows: Vec<Vec<u8>> = redis::cmd("LRANGE")
            .arg(&self.entries)
            .arg(0)
            .arg(-1)
            .query_async(&mut self.server.commands().await?)
            .await
            .map_err(failed)?;
        let mut entries: Vec<_> = rows
            .iter()
            .filter_map(|row| decode(row))
            .filter(|entry| {
                options
                    .agent_id
                    .as_ref()
                    .is_none_or(|id| id == &entry.agent_id)
                    && options.status.is_none_or(|s| s == entry.status)
            })
            .take(if n == 0 { usize::MAX } else { n })
            .collect();
        entries.reverse();
        Ok(entries)
    }

    /// Confirm the Redis subscription before returning.
    ///
    /// # Errors
    /// Reports a closed backend or a failed subscription.
    pub async fn subscribe(&self, callback: StatusCallback) -> Result<(), RoomKitError> {
        let guard = self.local.lock().await;
        let local = guard
            .as_ref()
            .ok_or_else(|| RoomKitError::Runtime("RedisStatusBackend is closed".into()))?;
        self.feed.listen(&self.events).await?;
        local.subscribe(callback).await;
        Ok(())
    }
}

// The core status trait has no error channel. Direct callers and the
// Python binding use the fallible methods above.
impl StatusBackend for RedisStatusBackend {
    fn publish(&self, entry: StatusEntry) -> Answer<'_, ()> {
        Box::pin(async move {
            if self.publish(entry).await.is_err() {
                tracing::error!("Redis status publish failed");
            }
        })
    }
    fn recent(&self, n: usize, options: RecentOptions) -> Answer<'_, Vec<StatusEntry>> {
        Box::pin(async move {
            self.recent(n, options).await.unwrap_or_else(|_| {
                tracing::error!("Redis status history unavailable");
                Vec::new()
            })
        })
    }
    fn subscribe(&self, callback: StatusCallback) -> Answer<'_, ()> {
        Box::pin(async move {
            if self.subscribe(callback).await.is_err() {
                tracing::error!("Redis status subscription failed");
            }
        })
    }
    fn unsubscribe(&self, callback: StatusCallback) -> Answer<'_, ()> {
        Box::pin(async move {
            if let Some(local) = self.local.lock().await.as_ref() {
                local.unsubscribe(callback).await;
            }
        })
    }
    fn close(&self) -> Answer<'_, ()> {
        Box::pin(async move {
            self.local.lock().await.take();
            self.feed.close().await;
            self.server.close().await;
        })
    }
}
