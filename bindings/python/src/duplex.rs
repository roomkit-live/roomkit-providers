//! The same duplex.cpp session and process lifecycle as the Rust API.
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
};
use roomkit_providers_duplex_cpp::{DuplexCppEngine, Request};
use std::sync::Arc;

#[pyclass(frozen, module = "roomkit_providers._native")]
pub(super) struct DuplexCpp(Kept<Arc<DuplexCppEngine>>);

impl DuplexCpp {
    fn engine(&self) -> PyResult<Arc<DuplexCppEngine>> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("duplex.cpp engine released"))
    }
}

#[pymethods]
impl DuplexCpp {
    #[new]
    fn new(config: &str) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let cfg = serde_json::from_str(config)
            .map_err(|_| PyValueError::new_err("invalid duplex.cpp configuration"))?;
        let engine = DuplexCppEngine::new(cfg).map_err(|e| PyValueError::new_err(e.to_string()))?;
        fork::mark_started();
        Ok(Self(Kept::new(Arc::new(engine))))
    }

    fn request<'py>(&self, py: Python<'py>, payload: &str) -> PyResult<Bound<'py, PyAny>> {
        let engine = self.engine()?;
        let request: Request = serde_json::from_str(payload)
            .map_err(|_| PyValueError::new_err("invalid duplex.cpp request"))?;
        runtime::call(py, "duplex.cpp", async move {
            engine
                .request(request)
                .await
                .map_err(|e| Failure::operation(&e.to_string(), "duplex.cpp"))
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let engine = self.engine()?;
        runtime::call(py, "duplex.cpp", async move {
            engine.close().await;
            Ok(())
        })
    }
}
