//! Chert iMessage delivery over the common Python runtime.

use roomkit_ai::{ProviderError, ProviderErrorOptions};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use roomkit_core::model::{ChannelId, RoomEvent};
use roomkit_providers_chert::{ChertEvents, ChertIMessage, ReadError};

use super::errors::{Failure, guarded};
use super::fork::{Kept, ensure_unforked};
use super::{provider::written, runtime};

fn read_failure(error: ReadError) -> Failure {
    let options = ProviderErrorOptions {
        provider: "chert".into(),
        status_code: if let ReadError::Http(status) = error {
            Some(status)
        } else {
            None
        },
        ..ProviderErrorOptions::default()
    };
    Failure::from(ProviderError::new(error.to_string(), options))
}

fn channel(id: &str) -> PyResult<ChannelId> {
    ChannelId::new(id).map_err(|_| PyValueError::new_err("invalid RoomKit channel ID"))
}

fn invalid() -> PyErr {
    PyValueError::new_err("invalid Chert client configuration")
}

#[derive(Debug)]
#[pyclass(frozen, name = "_ChertIMessage", module = "roomkit_providers._native")]
pub(super) struct Sender(Kept<ChertIMessage>);

impl Sender {
    fn held(&self) -> PyResult<&ChertIMessage> {
        ensure_unforked()?;
        self.0
            .get()
            .ok_or_else(|| PyRuntimeError::new_err("released Chert client"))
    }
}

#[pymethods]
impl Sender {
    #[staticmethod]
    fn dedicated(
        py: Python<'_>,
        tenant: &str,
        secret: &str,
        webhook: Option<&str>,
        timeout: f64,
        connect: f64,
    ) -> PyResult<Self> {
        guarded(py, "chert", || {
            ensure_unforked()?;
            let client = ChertIMessage::dedicated(tenant, secret, webhook, timeout, connect)
                .map_err(|_| invalid())?;
            Ok(Self(Kept::new(client)))
        })
    }

    #[staticmethod]
    fn shared(
        py: Python<'_>,
        project: &str,
        line: &str,
        key: &str,
        contacts: HashMap<String, String>,
        timeout: f64,
        connect: f64,
    ) -> PyResult<Self> {
        guarded(py, "chert", || {
            ensure_unforked()?;
            let client = ChertIMessage::shared(
                project.parse().map_err(|_| invalid())?,
                line.parse().map_err(|_| invalid())?,
                key,
                contacts,
                timeout,
                connect,
            )
            .map_err(|_| invalid())?;
            Ok(Self(Kept::new(client)))
        })
    }

    fn send<'py>(
        &self,
        py: Python<'py>,
        event_json: &str,
        to: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        guarded(py, "chert", || {
            let provider = self.held()?.clone();
            let event: RoomEvent = serde_json::from_str(event_json)
                .map_err(|_| PyValueError::new_err("invalid RoomKit event"))?;
            runtime::call(py, "chert", async move {
                written(&provider.send(&event, &to).await, "the Chert receipt")
            })
        })
    }

    fn send_to_handle<'py>(
        &self,
        py: Python<'py>,
        event_json: &str,
        handle: String,
        phone_line_id: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        guarded(py, "chert", || {
            let provider = self.held()?.clone();
            let event: RoomEvent = serde_json::from_str(event_json)
                .map_err(|_| PyValueError::new_err("invalid RoomKit event"))?;
            runtime::call(py, "chert", async move {
                let result = provider
                    .send_to_handle(&event, &handle, phone_line_id.as_deref())
                    .await;
                written(&result, "the Chert receipt")
            })
        })
    }

    fn inbox<'py>(&self, py: Python<'py>, channel_id: &str) -> PyResult<Bound<'py, PyAny>> {
        guarded(py, "chert", || {
            let provider = self.held()?.clone();
            let id = channel(channel_id)?;
            runtime::call(py, "chert", async move {
                let messages = provider.inbox(&id).await.map_err(read_failure)?;
                written(&messages, "the Chert inbox")
            })
        })
    }

    fn message_status<'py>(
        &self,
        py: Python<'py>,
        message_id: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        guarded(py, "chert", || {
            let provider = self.held()?.clone();
            runtime::call(py, "chert", async move {
                let result = provider
                    .message_status(&message_id)
                    .await
                    .map_err(read_failure)?;
                written(&result, "the Chert message status")
            })
        })
    }

    fn webhook(
        &self,
        payload: &[u8],
        signature: &str,
        channel_id: &str,
    ) -> PyResult<Option<String>> {
        let message = self
            .held()?
            .webhook(payload, signature, &channel(channel_id)?)
            .map_err(|err| PyValueError::new_err(err.to_string()))?;
        message
            .map(|msg| {
                serde_json::to_string(&msg)
                    .map_err(|_| PyValueError::new_err("invalid Chert inbound message"))
            })
            .transpose()
    }

    fn events(&self, channel_id: &str, since: Option<String>) -> PyResult<Events> {
        let reader = self
            .held()?
            .events(channel(channel_id)?, since)
            .map_err(|err| PyValueError::new_err(err.to_string()))?;
        Ok(Events(Kept::new(Arc::new(Mutex::new(reader)))))
    }

    fn verify_signature(&self, payload: &[u8], signature: &str) -> PyResult<bool> {
        Ok(self.held()?.verify_signature(payload, signature))
    }

    fn _replaying(&self, port: u16) -> PyResult<Self> {
        let mut sender = self.held()?.clone();
        if !sender.point_at(([127, 0, 0, 1], port).into()) {
            return Err(invalid());
        }
        Ok(Self(Kept::new(sender)))
    }
}

#[derive(Debug)]
#[pyclass(frozen, name = "_ChertEvents", module = "roomkit_providers._native")]
pub(super) struct Events(Kept<Arc<Mutex<ChertEvents>>>);

#[pymethods]
impl Events {
    fn next<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        guarded(py, "chert", || {
            ensure_unforked()?;
            let reader = Arc::clone(
                self.0
                    .get()
                    .ok_or_else(|| PyRuntimeError::new_err("released Chert reader"))?,
            );
            runtime::call(py, "chert", async move {
                let message = reader.lock().await.next().await.map_err(read_failure)?;
                written(&message, "the Chert event")
            })
        })
    }
}
