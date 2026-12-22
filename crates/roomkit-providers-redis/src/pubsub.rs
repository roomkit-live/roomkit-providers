//! One confirmed subscription per Redis channel. A broken connection is
//! replaced together with its complete subscription set.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::time::Duration;

use futures_util::StreamExt;
use redis::aio::{PubSubSink, PubSubStream};
use roomkit::RoomKitError;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use crate::server::{BOUND, failed};

type Dispatch = Arc<dyn Fn(redis::Msg) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

#[derive(Default)]
struct State {
    channels: BTreeSet<String>,
    sink: Option<PubSubSink>,
    reader: Option<JoinHandle<()>>,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(task) = self.reader.take() {
            task.abort();
        }
    }
}

pub(super) struct Feed {
    client: redis::Client,
    dispatch: Dispatch,
    state: Arc<Mutex<State>>,
}

async fn bounded<T>(work: impl Future<Output = redis::RedisResult<T>>) -> Result<T, RoomKitError> {
    timeout(BOUND, work)
        .await
        .map_err(|_| RoomKitError::Timeout)?
        .map_err(failed)
}

impl Feed {
    pub(super) fn new(client: redis::Client, dispatch: Dispatch) -> Self {
        Self {
            client,
            dispatch,
            state: Arc::default(),
        }
    }

    pub(super) async fn listen(&self, channel: &str) -> Result<(), RoomKitError> {
        let mut state = self.state.lock().await;
        if state.channels.contains(channel) && state.sink.is_some() {
            return Ok(());
        }
        if let Some(sink) = state.sink.as_mut() {
            bounded(sink.subscribe(channel)).await?;
        } else {
            let mut socket = bounded(self.client.get_async_pubsub()).await?;
            let mut channels = state.channels.clone();
            channels.insert(channel.to_owned());
            bounded(socket.subscribe(channels.into_iter().collect::<Vec<_>>())).await?;
            let (sink, stream) = socket.split();
            if let Some(old) = state.reader.take() {
                old.abort();
            }
            state.sink = Some(sink);
            state.reader = Some(tokio::spawn(read(
                Arc::downgrade(&self.state),
                self.client.clone(),
                stream,
                Arc::clone(&self.dispatch),
            )));
        }
        state.channels.insert(channel.to_owned());
        Ok(())
    }

    pub(super) async fn forget(&self, channel: &str) {
        let mut state = self.state.lock().await;
        state.channels.remove(channel);
        if state.channels.is_empty() {
            *state = State::default();
        } else if let Some(sink) = state.sink.as_mut()
            && bounded(sink.unsubscribe(channel)).await.is_err()
        {
            tracing::warn!("Redis unsubscribe failed");
        }
    }

    pub(super) async fn close(&self) {
        *self.state.lock().await = State::default();
    }
}

async fn read(
    weak: Weak<Mutex<State>>,
    client: redis::Client,
    mut stream: PubSubStream,
    dispatch: Dispatch,
) {
    loop {
        match timeout(BOUND, stream.next()).await {
            Ok(Some(message)) => {
                dispatch(message).await;
                continue;
            }
            Err(_) => {
                let Some(state) = weak.upgrade() else { return };
                let mut guard = state.lock().await;
                if let Some(sink) = guard.sink.as_mut()
                    && bounded(sink.ping::<redis::Value>()).await.is_ok()
                {
                    continue;
                }
            }
            Ok(None) => {}
        }
        tracing::warn!("Redis subscription disconnected, reconnecting");
        let Some(replacement) = reconnect(&weak, &client).await else {
            return;
        };
        stream = replacement;
    }
}

async fn reconnect(weak: &Weak<Mutex<State>>, client: &redis::Client) -> Option<PubSubStream> {
    weak.upgrade()?.lock().await.sink = None;
    loop {
        sleep(Duration::from_secs(1)).await;
        let Ok(mut socket) = bounded(client.get_async_pubsub()).await else {
            continue;
        };
        let state = weak.upgrade()?;
        let mut guard = state.lock().await;
        if guard.channels.is_empty() {
            return None;
        }
        let channels = guard.channels.iter().collect::<Vec<_>>();
        if bounded(socket.subscribe(channels)).await.is_ok() {
            let (sink, stream) = socket.split();
            guard.sink = Some(sink);
            return Some(stream);
        }
    }
}
