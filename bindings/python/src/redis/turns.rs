//! The Python SDK owns the distributed node. Its broker and registry use
//! the same native connections, scripts and message format as a Rust node.

use std::collections::BTreeMap;
use std::sync::Arc;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use roomkit::turns::{
    Beat, BeatWriter, BrokerMessage, TurnBroker, TurnInbox, TurnRegistry, TurnTimeouts,
};
use roomkit_providers_redis::{RedisTurnBackend, RedisTurnBackendOptions};
use tokio::sync::Mutex;

use super::{call, duration, held};
use crate::fork::{self, Kept};

type Message = (String, String, String, String, String);
type Pulse = (
    String,
    u64,
    BTreeMap<String, String>,
    Vec<String>,
    Vec<String>,
    Vec<String>,
    bool,
);

fn heartbeat((node, generation, declared, undeclared, gone, running, owner): Pulse) -> Beat {
    Beat {
        node,
        generation,
        declared,
        undeclared,
        gone,
        running,
        owner,
    }
}

#[pyclass(frozen, name = "_RedisTurns", module = "roomkit_providers._native")]
pub(crate) struct Turns(Kept<RedisTurnBackend>);

#[pyclass(frozen, name = "_RedisInbox", module = "roomkit_providers._native")]
pub(crate) struct Reader(Kept<Arc<Mutex<Box<dyn TurnInbox>>>>);

#[pyclass(frozen, name = "_RedisWriter", module = "roomkit_providers._native")]
pub(crate) struct Writer(Kept<Arc<Mutex<Box<dyn BeatWriter>>>>);

#[pymethods]
impl Turns {
    #[new]
    fn new(url: Option<&str>, key_prefix: String, heartbeat_timeout: f64) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let options = RedisTurnBackendOptions {
            key_prefix,
            timeouts: TurnTimeouts {
                heartbeat_timeout: duration(heartbeat_timeout)?,
                ..TurnTimeouts::default()
            },
            ..RedisTurnBackendOptions::default()
        };
        let backend = RedisTurnBackend::new(url, options)
            .map_err(|_| PyValueError::new_err("Invalid Redis turn backend URL"))?;
        fork::mark_started();
        Ok(Self(Kept::new(backend)))
    }

    fn post<'py>(
        &self,
        py: Python<'py>,
        node: String,
        messages: Vec<Message>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let broker = held(&self.0)?.broker();
        call(py, async move {
            let batch: Vec<_> = messages
                .into_iter()
                .map(|(kind, sender, body, target, reference)| BrokerMessage {
                    kind,
                    sender,
                    body,
                    target,
                    reference,
                })
                .collect();
            broker.post(&node, &batch).await
        })
    }

    fn acknowledge<'py>(
        &self,
        py: Python<'py>,
        node: String,
        ids: Vec<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let broker = held(&self.0)?.broker();
        call(py, async move { broker.acknowledge(&node, &ids).await })
    }

    fn inbox<'py>(&self, py: Python<'py>, node: String, block: f64) -> PyResult<Bound<'py, PyAny>> {
        let broker = held(&self.0)?.broker();
        let block = duration(block)?;
        call(py, async move {
            let reader = broker.inbox(&node, block).await?;
            Ok(Reader(Kept::new(Arc::new(Mutex::new(reader)))))
        })
    }

    fn connect<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let registry = held(&self.0)?.registry();
        call(py, async move { registry.connect().await })
    }

    fn connected(&self) -> PyResult<bool> {
        Ok(held(&self.0)?.registry().connected())
    }

    fn beat<'py>(&self, py: Python<'py>, beat: Pulse) -> PyResult<Bound<'py, PyAny>> {
        let registry = held(&self.0)?.registry();
        call(py, async move { registry.beat(&heartbeat(beat)).await })
    }

    fn beater<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let registry = held(&self.0)?.registry();
        call(py, async move {
            let writer = registry.beater().await?;
            Ok(Writer(Kept::new(Arc::new(Mutex::new(writer)))))
        })
    }

    fn view<'py>(&self, py: Python<'py>, forget_after_ms: i64) -> PyResult<Bound<'py, PyAny>> {
        let registry = held(&self.0)?.registry();
        call(py, async move {
            let view = registry.view(forget_after_ms).await?;
            Ok((view.now, view.executors, view.owners))
        })
    }

    fn forget_owner<'py>(&self, py: Python<'py>, node: String) -> PyResult<Bound<'py, PyAny>> {
        let registry = held(&self.0)?.registry();
        call(py, async move { registry.forget_owner(&node).await })
    }

    fn beats<'py>(
        &self,
        py: Python<'py>,
        members: Vec<String>,
        running: Vec<(String, Vec<String>)>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let registry = held(&self.0)?.registry();
        call(py, async move {
            let members: Vec<_> = members.iter().map(String::as_str).collect();
            let running: Vec<_> = running
                .iter()
                .map(|(node, turns)| (node.as_str(), turns.iter().map(String::as_str).collect()))
                .collect();
            let beats = registry.beats(&members, &running).await?;
            Ok((beats.last, beats.running))
        })
    }

    fn holder<'py>(
        &self,
        py: Python<'py>,
        channel: String,
        room: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let registry = held(&self.0)?.registry();
        call(py, async move { registry.holder(&channel, &room).await })
    }

    fn hold<'py>(
        &self,
        py: Python<'py>,
        channel: String,
        room: String,
        member: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let registry = held(&self.0)?.registry();
        call(
            py,
            async move { registry.hold(&channel, &room, &member).await },
        )
    }

    fn forget_holder<'py>(
        &self,
        py: Python<'py>,
        channel: String,
        room: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let registry = held(&self.0)?.registry();
        call(
            py,
            async move { registry.forget_holder(&channel, &room).await },
        )
    }

    fn claim_presence<'py>(
        &self,
        py: Python<'py>,
        channel: String,
        room: String,
        online: Option<bool>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let registry = held(&self.0)?.registry();
        call(py, async move {
            registry.claim_presence(&channel, &room, online).await
        })
    }
}

#[pymethods]
impl Reader {
    fn read<'py>(&self, py: Python<'py>, last: String) -> PyResult<Bound<'py, PyAny>> {
        let reader = Arc::clone(held(&self.0)?);
        call(py, async move {
            let entries = reader.lock().await.read(&last).await?;
            Ok(entries
                .into_iter()
                .map(|entry| {
                    let fields = entry
                        .message
                        .map(|m| (m.kind, m.sender, m.body, m.target, m.reference));
                    (entry.id, fields)
                })
                .collect::<Vec<_>>())
        })
    }
}

#[pymethods]
impl Writer {
    fn beat<'py>(&self, py: Python<'py>, beat: Pulse) -> PyResult<Bound<'py, PyAny>> {
        let writer = Arc::clone(held(&self.0)?);
        call(py, async move {
            writer.lock().await.beat(&heartbeat(beat)).await
        })
    }
}
