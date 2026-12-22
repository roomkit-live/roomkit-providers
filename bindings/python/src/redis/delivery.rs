//! Python runs the SDK worker. Rust holds the leases and performs every
//! durable transition, including retries with the worker's latest outcome.

use std::time::Duration;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use roomkit::{
    DeliveryBackend, DeliveryBackendError, DeliveryItem, DequeueOptions, GetDeadLetterItemsOptions,
    NackOptions, RoomKitError,
};
use roomkit_providers_redis::{RedisDeliveryBackend, RedisDeliveryBackendOptions};

use super::{call, held};
use crate::fork::{self, Kept};

fn queue(backend: &RedisDeliveryBackend) -> &dyn DeliveryBackend {
    backend
}

fn failure(error: DeliveryBackendError) -> RoomKitError {
    error.downcast::<RoomKitError>().map_or_else(
        |_| RoomKitError::Runtime("Redis delivery failed".into()),
        |cause| *cause,
    )
}

fn seconds(value: f64) -> PyResult<Duration> {
    Duration::try_from_secs_f64(value)
        .map_err(|_| PyValueError::new_err("Invalid Redis delivery interval"))
}

fn item(data: &str) -> PyResult<DeliveryItem> {
    serde_json::from_str(data).map_err(|_| PyValueError::new_err("Invalid delivery item"))
}

fn items(rows: &[DeliveryItem]) -> Result<Vec<String>, RoomKitError> {
    rows.iter()
        .map(|row| {
            serde_json::to_string(row)
                .map_err(|_| RoomKitError::Value("Invalid delivery item".into()))
        })
        .collect()
}

#[pyclass(frozen, name = "_RedisDelivery", module = "roomkit_providers._native")]
pub(crate) struct Delivery(Kept<RedisDeliveryBackend>);

#[pymethods]
impl Delivery {
    #[new]
    fn new(
        url: &str,
        stream_prefix: String,
        group_name: String,
        max_dead_letter_size: usize,
        claim_idle_seconds: f64,
        retry_delay: f64,
        max_retry_delay: f64,
    ) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let options = RedisDeliveryBackendOptions {
            stream_prefix,
            group_name,
            max_dead_letter_size,
            claim_idle_seconds: seconds(claim_idle_seconds)?,
            retry_delay: seconds(retry_delay)?,
            max_retry_delay: seconds(max_retry_delay)?,
        };
        let backend = RedisDeliveryBackend::new(Some(url), options)
            .map_err(|_| PyValueError::new_err("Invalid Redis delivery URL or intervals"))?;
        fork::mark_started();
        Ok(Self(Kept::new(backend)))
    }

    fn prepare<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let backend = held(&self.0)?.clone();
        call(py, async move { backend.prepare().await })
    }

    fn enqueue<'py>(&self, py: Python<'py>, data: &str) -> PyResult<Bound<'py, PyAny>> {
        let backend = held(&self.0)?.clone();
        let request = item(data)?;
        call(py, async move {
            queue(&backend).enqueue(request).await.map_err(failure)
        })
    }

    fn dequeue<'py>(
        &self,
        py: Python<'py>,
        worker: String,
        batch_size: usize,
        timeout: f64,
    ) -> PyResult<Bound<'py, PyAny>> {
        let backend = held(&self.0)?.clone();
        let options = DequeueOptions {
            batch_size,
            timeout: seconds(timeout)?,
        };
        call(py, async move {
            items(
                &queue(&backend)
                    .dequeue(&worker, options)
                    .await
                    .map_err(failure)?,
            )
        })
    }

    fn settle<'py>(
        &self,
        py: Python<'py>,
        id: String,
        data: Option<&str>,
        bury: bool,
        error: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let backend = held(&self.0)?.clone();
        let request = data.map(item).transpose()?;
        call(py, async move {
            let queue = queue(&backend);
            if let Some(request) = request {
                queue.executed(&request).await.map_err(failure)?;
                if bury {
                    queue
                        .dead_letter(&id, &error.unwrap_or_default())
                        .await
                        .map_err(failure)
                } else {
                    queue
                        .nack(&id, NackOptions { error })
                        .await
                        .map_err(failure)
                }
            } else {
                queue.ack(&id).await.map_err(failure)
            }
        })
    }

    fn depth<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let backend = held(&self.0)?.clone();
        call(py, async move {
            queue(&backend).get_queue_depth().await.map_err(failure)
        })
    }

    fn dead_letters<'py>(&self, py: Python<'py>, limit: usize) -> PyResult<Bound<'py, PyAny>> {
        let backend = held(&self.0)?.clone();
        call(py, async move {
            let options = GetDeadLetterItemsOptions { limit };
            items(
                &queue(&backend)
                    .get_dead_letter_items(options)
                    .await
                    .map_err(failure)?,
            )
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let backend = held(&self.0)?.clone();
        call(
            py,
            async move { queue(&backend).close().await.map_err(failure) },
        )
    }
}
