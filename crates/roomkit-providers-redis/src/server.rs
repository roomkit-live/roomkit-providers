//! The shared command connection and independent blocking reads.
//! Never include Redis errors, URLs or message payloads in diagnostics.

use std::time::Duration;

use crate::commands::{Commands, Connection};
use redis::aio::MultiplexedConnection;
use roomkit::RoomKitError;

pub(crate) const BOUND: Duration = Duration::from_secs(5);

pub(crate) fn failed(error: redis::RedisError) -> RoomKitError {
    let timeout = error.is_timeout();
    drop(error);
    if timeout {
        RoomKitError::Timeout
    } else {
        RoomKitError::Runtime("Redis operation failed".into())
    }
}

pub(crate) struct Server {
    pub(crate) client: redis::Client,
    commands: Commands,
}

impl Server {
    pub(crate) fn new(url: Option<&str>) -> Result<Self, RoomKitError> {
        let client = redis::Client::open(url.unwrap_or("redis://localhost:6379"))
            .map_err(|_| RoomKitError::Value("Invalid Redis URL".into()))?;
        Ok(Self {
            client,
            commands: Commands::default(),
        })
    }

    pub(crate) async fn commands(&self) -> Result<Connection, RoomKitError> {
        self.commands
            .open(&self.client, BOUND)
            .await
            .map_err(failed)
    }

    pub(crate) async fn reader(&self) -> Result<MultiplexedConnection, RoomKitError> {
        let config = redis::AsyncConnectionConfig::new()
            .set_connection_timeout(Some(BOUND))
            .set_response_timeout(Some(BOUND + Duration::from_secs(1)));
        self.client
            .get_multiplexed_async_connection_with_config(&config)
            .await
            .map_err(failed)
    }

    pub(crate) async fn close(&self) {
        self.commands.close().await;
    }
}
