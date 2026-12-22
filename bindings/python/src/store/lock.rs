//! Each acquired Python guard owns one native room lock until release or drop.

use std::sync::{Mutex, PoisonError};

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use roomkit::{RoomKitError, RoomLock, RoomLockManager, model::RoomId};
use roomkit_providers_postgres::{PostgresAdvisoryLockManager, PostgresAdvisoryLockManagerOptions};

use super::Reply;
use crate::fork::{self, Kept};
use crate::runtime;

const LABEL: &str = "PostgresAdvisoryLockManager";

#[pyclass(
    frozen,
    name = "_PostgresAdvisoryLockManager",
    module = "roomkit_providers._native"
)]
pub(crate) struct PythonLocks(Kept<PostgresAdvisoryLockManager>);

#[pyclass(frozen, name = "_PostgresLock", module = "roomkit_providers._native")]
pub(crate) struct PythonLock(Kept<Mutex<Option<Box<dyn RoomLock>>>>);

fn refused(error: RoomKitError) -> Reply {
    if let RoomKitError::Value(message) = error {
        return ("value", message);
    }
    if let RoomKitError::Runtime(message) = error
        && message == "PostgresAdvisoryLockManager.init() must be called before use"
    {
        return ("unavailable", message);
    }
    ("unavailable", "Postgres advisory lock unavailable".into())
}

fn reply(result: Result<(), RoomKitError>) -> Reply {
    result.map_or_else(refused, |()| ("", String::new()))
}

impl PythonLocks {
    fn manager(&self) -> PyResult<PostgresAdvisoryLockManager> {
        fork::ensure_unforked()?;
        self.0.get().cloned().ok_or_else(closed)
    }
}

fn closed() -> PyErr {
    PyRuntimeError::new_err("Postgres advisory lock closed")
}

#[pymethods]
impl PythonLocks {
    #[new]
    fn new(dsn: Option<String>, min_size: usize, max_size: usize) -> PyResult<Self> {
        fork::ensure_unforked()?;
        fork::mark_started();
        let options = PostgresAdvisoryLockManagerOptions {
            dsn,
            pool: None,
            min_size,
            max_size,
        };
        Ok(Self(Kept::new(PostgresAdvisoryLockManager::new(options))))
    }

    fn init<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let manager = self.manager()?;
        runtime::call(py, LABEL, async move { Ok(reply(manager.init().await)) })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let manager = self.manager()?;
        runtime::call(py, LABEL, async move { Ok(reply(manager.close().await)) })
    }

    fn acquire<'py>(&self, py: Python<'py>, room_id: String) -> PyResult<Bound<'py, PyAny>> {
        let manager = self.manager()?;
        let room = RoomId::new(room_id).map_err(|_| PyValueError::new_err("Invalid room id"))?;
        runtime::call(py, LABEL, async move {
            Ok(match manager.locked(&room).await {
                Ok(lock) => (
                    "",
                    String::new(),
                    Some(PythonLock(Kept::new(Mutex::new(Some(lock))))),
                ),
                Err(error) => {
                    let (kind, message) = refused(error);
                    (kind, message, None)
                }
            })
        })
    }
}

#[pymethods]
impl PythonLock {
    fn release<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        fork::ensure_unforked()?;
        let lock = self
            .0
            .get()
            .ok_or_else(closed)?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        runtime::call(py, LABEL, async move {
            Ok(reply(match lock {
                Some(lock) => lock.release().await,
                None => Ok(()),
            }))
        })
    }
}
