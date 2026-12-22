//! Shared boundary for Redis operations on the provider runtime.

use std::future::Future;
use std::time::Duration;

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use roomkit::RoomKitError;

use crate::fork::{self, Kept};
use crate::runtime;

mod delivery;
mod events;
mod turns;
pub(super) use delivery::Delivery;
pub(super) use events::{Realtime, Status, Subscription};

pub(super) use turns::{Reader, Turns, Writer};

fn held<T>(resource: &Kept<T>) -> PyResult<&T> {
    fork::ensure_unforked()?;
    resource
        .get()
        .ok_or_else(|| PyRuntimeError::new_err("Redis connection closed"))
}

fn duration(seconds: f64) -> PyResult<Duration> {
    Duration::try_from_secs_f64(seconds)
        .map(|d| d.max(Duration::from_millis(1)))
        .map_err(|_| PyValueError::new_err("Invalid Redis operation duration"))
}

// Never forward a driver's error text. It can contain credentials or a message body.
fn call<'py, T>(
    py: Python<'py>,
    work: impl Future<Output = Result<T, RoomKitError>> + Send + 'static,
) -> PyResult<Bound<'py, PyAny>>
where
    T: for<'a> IntoPyObject<'a> + Send + 'static,
{
    runtime::call(py, "Redis", async move {
        Ok(match work.await {
            Ok(value) => ("", Some(value)),
            Err(RoomKitError::Timeout) => ("timeout", None),
            Err(_) => ("unavailable", None),
        })
    })
}
