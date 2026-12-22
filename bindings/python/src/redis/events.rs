//! The Rust backend owns Redis, the reader and the per-subscriber queues.
//! A Python callback consumes one event at a time on its own asyncio loop.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use roomkit::RoomKitError;
use roomkit::orchestration::backend::{RecentOptions, StatusBackend};
use roomkit::orchestration::{StatusCallback, StatusEntry};
use roomkit::realtime::{EphemeralEvent, RealtimeBackend};
use roomkit_providers_redis::{
    RedisRealtimeBackend, RedisRealtimeBackendOptions, RedisStatusBackend,
    RedisStatusBackendOptions,
};
use serde::Serialize;
use tokio::sync::{Mutex, mpsc, oneshot};

use super::{call, held};
use crate::fork::{self, Kept};

#[pyclass(frozen, name = "_RedisStatus", module = "roomkit_providers._native")]
pub(crate) struct Status(Kept<Arc<RedisStatusBackend>>);

#[pyclass(frozen, name = "_RedisRealtime", module = "roomkit_providers._native")]
pub(crate) struct Realtime(Kept<Arc<RedisRealtimeBackend>>);

enum Source {
    Status(Arc<RedisStatusBackend>, StatusCallback),
    Realtime(Arc<RedisRealtimeBackend>, String),
}

type Notification = (String, oneshot::Sender<()>);
type Callback<T> = Arc<dyn Fn(T) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

struct Inbox {
    reader: mpsc::Receiver<Notification>,
    previous: Option<oneshot::Sender<()>>,
}

fn callback<T: Serialize + Send + 'static>() -> (Callback<T>, Inbox) {
    let (sender, reader) = mpsc::channel(1);
    let notify = move |entry: T| -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let sender = sender.clone();
        Box::pin(async move {
            let Ok(data) = serde_json::to_string(&entry) else {
                return;
            };
            let (ack, done) = oneshot::channel();
            if sender.send((data, ack)).await.is_ok() {
                drop(done.await);
            }
        })
    };
    (
        Arc::new(notify),
        Inbox {
            reader,
            previous: None,
        },
    )
}

#[pyclass(
    frozen,
    name = "_RedisSubscription",
    module = "roomkit_providers._native"
)]
pub(crate) struct Subscription {
    source: Kept<Arc<Source>>,
    inbox: Kept<Arc<Mutex<Inbox>>>,
}

impl Subscription {
    fn new(source: Source, inbox: Inbox) -> Self {
        Self {
            source: Kept::new(Arc::new(source)),
            inbox: Kept::new(Arc::new(Mutex::new(inbox))),
        }
    }
}

#[pymethods]
impl Subscription {
    fn read<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inbox = Arc::clone(held(&self.inbox)?);
        call(py, async move {
            let mut inbox = inbox.lock().await;
            // Reading again releases the previous callback. While it runs,
            // queue overflow and deduplication stay with the SDK.
            if let Some(ack) = inbox.previous.take() {
                let _ = ack.send(());
            }
            Ok(inbox.reader.recv().await.map(|(data, ack)| {
                inbox.previous = Some(ack);
                data
            }))
        })
    }

    fn stop<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let source = Arc::clone(held(&self.source)?);
        call(py, async move {
            match source.as_ref() {
                Source::Status(backend, subscriber) => {
                    backend.unsubscribe(Arc::clone(subscriber)).await;
                }
                Source::Realtime(backend, id) => {
                    backend.unsubscribe(id).await;
                }
            }
            Ok(())
        })
    }
}

#[pymethods]
impl Status {
    #[new]
    fn new(url: &str, key_prefix: String, max_entries: usize) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let backend = RedisStatusBackend::new(
            Some(url),
            RedisStatusBackendOptions {
                key_prefix,
                max_entries,
            },
        )
        .map_err(|_| PyValueError::new_err("Invalid Redis URL"))?;
        fork::mark_started();
        Ok(Self(Kept::new(Arc::new(backend))))
    }

    fn publish<'py>(&self, py: Python<'py>, data: &str) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(held(&self.0)?);
        let entry: StatusEntry = serde_json::from_str(data)
            .map_err(|_| PyValueError::new_err("Invalid status entry"))?;
        call(py, async move { backend.publish(entry).await })
    }

    fn recent<'py>(
        &self,
        py: Python<'py>,
        n: usize,
        agent_id: Option<String>,
        status: Option<&str>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(held(&self.0)?);
        let level = status.map(str::parse).transpose();
        call(py, async move {
            let Ok(status) = level else { return Ok(vec![]) };
            backend
                .recent(n, RecentOptions { agent_id, status })
                .await?
                .iter()
                .map(|entry| {
                    serde_json::to_string(entry)
                        .map_err(|_| RoomKitError::Value("Invalid status entry".into()))
                })
                .collect()
        })
    }

    fn subscribe<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(held(&self.0)?);
        call(py, async move {
            let (notify, inbox) = callback();
            backend.subscribe(Arc::clone(&notify)).await?;
            Ok(Subscription::new(Source::Status(backend, notify), inbox))
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(held(&self.0)?);
        call(py, async move {
            backend.close().await;
            Ok(())
        })
    }
}

#[pymethods]
impl Realtime {
    #[new]
    fn new(url: &str, channel_prefix: String, max_queue_size: usize) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let backend = RedisRealtimeBackend::new(
            Some(url),
            RedisRealtimeBackendOptions {
                channel_prefix,
                max_queue_size,
            },
        )
        .map_err(|_| PyValueError::new_err("Invalid Redis URL"))?;
        fork::mark_started();
        Ok(Self(Kept::new(Arc::new(backend))))
    }

    fn publish<'py>(
        &self,
        py: Python<'py>,
        channel: String,
        data: &str,
    ) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(held(&self.0)?);
        let event: EphemeralEvent = serde_json::from_str(data)
            .map_err(|_| PyValueError::new_err("Invalid realtime event"))?;
        call(py, async move { backend.publish(&channel, event).await })
    }

    fn subscribe<'py>(&self, py: Python<'py>, channel: String) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(held(&self.0)?);
        call(py, async move {
            let (notify, inbox) = callback();
            let id = backend.subscribe(&channel, notify).await?;
            Ok((
                id.clone(),
                Subscription::new(Source::Realtime(backend, id), inbox),
            ))
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(held(&self.0)?);
        call(py, async move {
            backend.close().await;
            Ok(())
        })
    }
}
