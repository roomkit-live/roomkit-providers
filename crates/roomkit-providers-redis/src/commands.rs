//! A response timeout does not invalidate a multiplexed connection in redis-rs.
//! Retire that generation for the next call without retrying an ambiguous write.
//! A connection manager supplied by the application keeps its own policy.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use redis::aio::{ConnectionLike, ConnectionManager, ConnectionManagerConfig};
use redis::{Cmd, Pipeline, RedisFuture, RedisResult, Value};
use tokio::sync::Mutex as AsyncMutex;

#[derive(Default)]
pub(crate) struct Commands {
    current: Mutex<Option<Connection>>,
    opening: AsyncMutex<()>,
}

#[derive(Clone)]
pub(crate) struct Connection {
    manager: ConnectionManager,
    retired: Option<Arc<AtomicBool>>,
}

impl Commands {
    pub(crate) fn new(injected: Option<ConnectionManager>) -> Self {
        Self {
            current: Mutex::new(injected.map(|manager| Connection {
                manager,
                retired: None,
            })),
            opening: AsyncMutex::default(),
        }
    }

    pub(crate) fn get(&self) -> Option<Connection> {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|connection| {
                connection
                    .retired
                    .as_ref()
                    .is_none_or(|flag| !flag.load(Ordering::Acquire))
            })
            .cloned()
    }

    pub(crate) async fn open(
        &self,
        client: &redis::Client,
        bound: Duration,
    ) -> RedisResult<Connection> {
        let _opening = self.opening.lock().await;
        if let Some(connection) = self.get() {
            return Ok(connection);
        }
        let config = ConnectionManagerConfig::new()
            .set_connection_timeout(Some(bound))
            .set_response_timeout(Some(bound))
            .set_number_of_retries(0);
        let manager = ConnectionManager::new_with_config(client.clone(), config).await?;
        let connection = Connection {
            manager,
            retired: Some(Arc::default()),
        };
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) = Some(connection.clone());
        Ok(connection)
    }

    pub(crate) async fn close(&self) {
        let _opening = self.opening.lock().await;
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

impl Connection {
    fn checked<T>(&self, result: RedisResult<T>) -> RedisResult<T> {
        if let (Some(retired), Err(error)) = (&self.retired, &result)
            && error.is_timeout()
        {
            retired.store(true, Ordering::Release);
        }
        result
    }
}

impl ConnectionLike for Connection {
    fn req_packed_command<'a>(&'a mut self, cmd: &'a Cmd) -> RedisFuture<'a, Value> {
        Box::pin(async move {
            let result = self.manager.req_packed_command(cmd).await;
            self.checked(result)
        })
    }

    fn req_packed_commands<'a>(
        &'a mut self,
        pipeline: &'a Pipeline,
        offset: usize,
        count: usize,
    ) -> RedisFuture<'a, Vec<Value>> {
        Box::pin(async move {
            let result = self
                .manager
                .req_packed_commands(pipeline, offset, count)
                .await;
            self.checked(result)
        })
    }

    fn get_db(&self) -> i64 {
        self.manager.get_db()
    }
}
