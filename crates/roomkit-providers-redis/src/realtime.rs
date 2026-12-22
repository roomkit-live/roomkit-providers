//! Ephemeral events over a shared Redis subscription. The core's local
//! backend supplies the bounded, independently drained callback queues.

use std::collections::HashMap;
use std::sync::Arc;

use roomkit::realtime::{
    EphemeralCallback, EphemeralEvent, InMemoryRealtime, InMemoryRealtimeOptions, RealtimeBackend,
    RealtimeFuture,
};
use roomkit::{ChannelError, RoomKitError};
use tokio::sync::Mutex;

use crate::pubsub::Feed;
use crate::server::{Server, failed};

/// Redis namespace and callback queue capacity.
#[derive(Debug, Clone)]
pub struct RedisRealtimeBackendOptions {
    /// Prefix for logical channel names, including room channels.
    pub channel_prefix: String,
    /// Maximum pending events per subscriber. The oldest is dropped on overflow.
    pub max_queue_size: usize,
}

impl Default for RedisRealtimeBackendOptions {
    fn default() -> Self {
        Self {
            channel_prefix: "roomkit:realtime".into(),
            max_queue_size: 100,
        }
    }
}

/// Fire-and-forget pub/sub. Disconnected subscribers miss events until reconnect.
pub struct RedisRealtimeBackend {
    server: Server,
    prefix: String,
    local: Arc<InMemoryRealtime>,
    feed: Feed,
    subscriptions: Mutex<Option<HashMap<String, String>>>,
}

impl std::fmt::Debug for RedisRealtimeBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisRealtimeBackend")
            .finish_non_exhaustive()
    }
}

impl RedisRealtimeBackend {
    /// Number of active local subscriptions.
    pub fn subscription_count(&self) -> usize {
        self.local.subscription_count()
    }

    /// Configure the backend. Connections open on first use.
    ///
    /// # Errors
    /// Returns a value error for an invalid URL.
    pub fn new(
        url: Option<&str>,
        options: RedisRealtimeBackendOptions,
    ) -> Result<Self, RoomKitError> {
        let server = Server::new(url)?;
        let local = Arc::new(InMemoryRealtime::new(InMemoryRealtimeOptions {
            max_queue_size: options.max_queue_size,
        }));
        let target = Arc::clone(&local);
        let feed = Feed::new(
            server.client.clone(),
            Arc::new(move |message| {
                let target = Arc::clone(&target);
                Box::pin(async move {
                    let Ok(event) = serde_json::from_slice(message.get_payload_bytes()) else {
                        tracing::warn!("Dropping malformed Redis realtime event");
                        return;
                    };
                    if target
                        .publish(message.get_channel_name(), event)
                        .await
                        .is_err()
                    {
                        tracing::warn!("Redis realtime dispatch failed");
                    }
                })
            }),
        );
        Ok(Self {
            server,
            local,
            feed,
            prefix: options.channel_prefix,
            subscriptions: Mutex::new(Some(HashMap::new())),
        })
    }

    /// Publish an event on its logical channel.
    ///
    /// # Errors
    /// Reports serialization and connection failures.
    pub async fn publish(&self, channel: &str, event: EphemeralEvent) -> Result<(), RoomKitError> {
        if self.subscriptions.lock().await.is_none() {
            return Ok(());
        }
        let data = serde_json::to_vec(&event)
            .map_err(|_| RoomKitError::Value("Invalid realtime event".into()))?;
        redis::cmd("PUBLISH")
            .arg(format!("{}:{channel}", self.prefix))
            .arg(data)
            .query_async(&mut self.server.commands().await?)
            .await
            .map_err(failed)
    }

    /// Wait for Redis to confirm the subscription.
    ///
    /// # Errors
    /// Reports a closed backend or a failed subscription.
    pub async fn subscribe(
        &self,
        channel: &str,
        callback: EphemeralCallback,
    ) -> Result<String, RoomKitError> {
        let mut guard = self.subscriptions.lock().await;
        let subs = guard
            .as_mut()
            .ok_or_else(|| RoomKitError::Runtime("RedisRealtimeBackend is closed".into()))?;
        let name = format!("{}:{channel}", self.prefix);
        self.feed.listen(&name).await?;
        let id = self.local.subscribe(&name, callback).await;
        subs.insert(id.clone(), name);
        Ok(id)
    }
}

impl RealtimeBackend for RedisRealtimeBackend {
    fn publish<'a>(
        &'a self,
        channel: &'a str,
        event: EphemeralEvent,
    ) -> RealtimeFuture<'a, Result<(), ChannelError>> {
        Box::pin(async move { self.publish(channel, event).await.map_err(Into::into) })
    }

    fn subscribe<'a>(
        &'a self,
        channel: &'a str,
        callback: EphemeralCallback,
    ) -> RealtimeFuture<'a, String> {
        Box::pin(async move {
            self.subscribe(channel, callback).await.unwrap_or_else(|_| {
                tracing::error!("Redis realtime subscription failed");
                String::new()
            })
        })
    }

    fn unsubscribe<'a>(&'a self, id: &'a str) -> RealtimeFuture<'a, bool> {
        Box::pin(async move {
            let mut guard = self.subscriptions.lock().await;
            let Some(subs) = guard.as_mut() else {
                return false;
            };
            let Some(name) = subs.remove(id) else {
                return false;
            };
            if !subs.values().any(|n| n == &name) {
                self.feed.forget(&name).await;
            }
            drop(guard);
            self.local.unsubscribe(id).await
        })
    }

    fn close(&self) -> RealtimeFuture<'_, ()> {
        Box::pin(async move {
            self.subscriptions.lock().await.take();
            self.feed.close().await;
            self.local.close().await;
            self.server.close().await;
        })
    }
}
