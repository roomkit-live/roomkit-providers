//! Redis Streams queue shared with Python workers. The server clocks retries
//! and checks the consumer before every renewal and settlement.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use roomkit::delivery::{RunWorkerLoopOptions, run_worker_loop};
use roomkit::{
    ConversationStore, DeliveryBackend, DeliveryBackendError, DeliveryItem, DeliveryItemStatus,
    DequeueOptions, GetDeadLetterItemsOptions, NackOptions, RoomKit, RoomKitError,
};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::server::{Server, failed};

mod claims;
mod settle;

type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, DeliveryBackendError>> + Send + 'a>>;

/// Configuration of a Redis Streams delivery queue.
#[derive(Clone, Debug)]
pub struct RedisDeliveryBackendOptions {
    /// Namespace for the pending stream, retry set and dead letters.
    pub stream_prefix: String,
    /// Workers in this consumer group share the load.
    pub group_name: String,
    /// Approximate maximum length of the dead-letter stream.
    pub max_dead_letter_size: usize,
    /// Reclaim idle work after this interval. Workers renew every third of it.
    pub claim_idle_seconds: Duration,
    /// Wait before the first retry. Zero retries immediately.
    pub retry_delay: Duration,
    /// Upper bound on the exponential retry delay.
    pub max_retry_delay: Duration,
}

impl Default for RedisDeliveryBackendOptions {
    fn default() -> Self {
        Self {
            stream_prefix: "roomkit:delivery".into(),
            group_name: "roomkit-workers".into(),
            max_dead_letter_size: 10_000,
            claim_idle_seconds: Duration::from_secs(60),
            retry_delay: Duration::from_secs(1),
            max_retry_delay: Duration::from_secs(60),
        }
    }
}

#[derive(Clone)]
struct Claim {
    entry: String,
    worker: String,
    item: DeliveryItem,
}

struct Queue {
    server: Server,
    options: RedisDeliveryBackendOptions,
    pending: String,
    dead: String,
    delayed: String,
    idle_ms: u64,
    claims: Mutex<HashMap<String, Claim>>,
    renewal: Mutex<Option<JoinHandle<()>>>,
    cursor: AsyncMutex<String>,
    ready: tokio::sync::OnceCell<()>,
    worker: AsyncMutex<Option<JoinHandle<()>>>,
}

impl Queue {
    fn claims(&self) -> MutexGuard<'_, HashMap<String, Claim>> {
        self.claims.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn group(&self) -> Result<(), RoomKitError> {
        self.ready
            .get_or_try_init(|| self.create_group())
            .await
            .copied()
    }

    async fn create_group(&self) -> Result<(), RoomKitError> {
        let result = redis::cmd("XGROUP")
            .arg("CREATE")
            .arg(&self.pending)
            .arg(&self.options.group_name)
            .arg("0")
            .arg("MKSTREAM")
            .query_async::<()>(&mut self.server.commands().await?)
            .await;
        match result {
            Err(error) if error.code() == Some("BUSYGROUP") => Ok(()),
            other => other.map_err(failed),
        }
    }

    async fn shutdown(&self) {
        let mut worker = self.worker.lock().await;
        if let Some(task) = worker.take() {
            task.abort();
            drop(task.await);
        }
        let renewal = self
            .renewal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(task) = renewal {
            task.abort();
            drop(task.await);
        }
        self.claims().clear();
        self.server.close().await;
    }
}

/// A persistent, at-least-once queue for Redis 6.2 or later. Close the kit
/// to stop its worker. Unsettled entries remain available for reclamation.
#[derive(Clone)]
pub struct RedisDeliveryBackend(Arc<Queue>);

impl std::fmt::Debug for RedisDeliveryBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisDeliveryBackend")
            .finish_non_exhaustive()
    }
}

impl RedisDeliveryBackend {
    // The Python SDK starts its own worker after preparing the consumer group.
    #[doc(hidden)]
    pub async fn prepare(&self) -> Result<(), RoomKitError> {
        self.0.group().await
    }

    /// Configure a queue. The first worker or dequeue creates the consumer group.
    ///
    /// # Errors
    /// Invalid Redis URL, claim interval or retry limits.
    pub fn new(
        url: Option<&str>,
        options: RedisDeliveryBackendOptions,
    ) -> Result<Self, RoomKitError> {
        if options.claim_idle_seconds.is_zero() || options.retry_delay > options.max_retry_delay {
            return Err(RoomKitError::Value(
                "Invalid Redis claim interval or retry delays".into(),
            ));
        }
        let idle_ms = u64::try_from(options.claim_idle_seconds.as_nanos().div_ceil(1_000_000))
            .ok()
            .filter(|ms| i64::try_from(*ms).is_ok())
            .ok_or_else(|| RoomKitError::Value("Invalid Redis claim interval".into()))?;
        let prefix = &options.stream_prefix;
        Ok(Self(Arc::new(Queue {
            server: Server::new(url)?,
            pending: format!("{prefix}:pending"),
            dead: format!("{prefix}:dead_letter"),
            delayed: format!("{prefix}:delayed"),
            idle_ms,
            options,
            ready: tokio::sync::OnceCell::new(),
            cursor: AsyncMutex::new("0-0".into()),
            claims: Mutex::default(),
            renewal: Mutex::default(),
            worker: AsyncMutex::default(),
        })))
    }
}

impl<S: ConversationStore> DeliveryBackend<S> for RedisDeliveryBackend {
    fn enqueue(&self, mut item: DeliveryItem) -> Answer<'_, ()> {
        Box::pin(async move {
            item.status = DeliveryItemStatus::Pending;
            redis::cmd("XADD")
                .arg(&self.0.pending)
                .arg("*")
                .arg("data")
                .arg(serde_json::to_vec(&item)?)
                .query_async::<()>(&mut self.0.server.commands().await?)
                .await
                .map_err(failed)?;
            Ok(())
        })
    }

    fn dequeue<'a>(
        &'a self,
        worker_id: &'a str,
        options: DequeueOptions,
    ) -> Answer<'a, Vec<DeliveryItem>> {
        Box::pin(async move { Ok(self.0.take(worker_id, options).await?) })
    }

    fn executed<'a>(&'a self, item: &'a DeliveryItem) -> Answer<'a, ()> {
        Box::pin(async move {
            if let Some(claim) = self.0.claims().get_mut(&item.id)
                && item.worker_id.as_ref() == Some(&claim.worker)
            {
                claim.item.outcome.clone_from(&item.outcome);
            }
            Ok(())
        })
    }

    fn ack<'a>(&'a self, id: &'a str) -> Answer<'a, ()> {
        self.0.settle(id, settle::Action::Ack)
    }

    fn nack<'a>(&'a self, id: &'a str, options: NackOptions) -> Answer<'a, ()> {
        self.0.settle(id, settle::Action::Retry(options.error))
    }

    fn dead_letter<'a>(&'a self, id: &'a str, error: &'a str) -> Answer<'a, ()> {
        self.0.settle(id, settle::Action::Bury(error.into()))
    }

    fn get_queue_depth(&self) -> Answer<'_, usize> {
        Box::pin(async move {
            let (pending, delayed): (usize, usize) = redis::pipe()
                .cmd("XLEN")
                .arg(&self.0.pending)
                .cmd("ZCARD")
                .arg(&self.0.delayed)
                .query_async(&mut self.0.server.commands().await?)
                .await
                .map_err(failed)?;
            Ok(pending + delayed)
        })
    }

    fn get_dead_letter_items(
        &self,
        options: GetDeadLetterItemsOptions,
    ) -> Answer<'_, Vec<DeliveryItem>> {
        Box::pin(async move { Ok(self.0.dead_letters(options.limit).await?) })
    }

    fn start(&self, kit: RoomKit<S>) -> Answer<'_, ()> {
        Box::pin(async move {
            let mut worker = self.0.worker.lock().await;
            if worker.is_some() {
                return Ok(());
            }
            self.0.group().await?;
            let backend = Arc::new(self.clone());
            *worker = Some(tokio::spawn(async move {
                let id = Uuid::new_v4().simple().to_string();
                let options = RunWorkerLoopOptions {
                    batch_size: 5,
                    poll_timeout: Duration::from_secs(2),
                };
                run_worker_loop(backend, kit, &id, options).await;
            }));
            Ok(())
        })
    }

    fn close(&self) -> Answer<'_, ()> {
        Box::pin(async move {
            self.0.shutdown().await;
            Ok(())
        })
    }
}
