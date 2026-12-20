//! Keep the sidecar session on the bridge runtime.
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
};
use pyo3::{exceptions::PyRuntimeError, prelude::*};
use roomkit_providers_fish_audio::atd::FishAtd;
use std::sync::Arc;
const LABEL: &str = "Fish ATD";

#[pyclass(frozen, name = "_FishAtd", module = "roomkit_providers._native")]
pub(super) struct Detector(Kept<Arc<FishAtd>>);

fn failed(error: &roomkit::ChannelError) -> Failure {
    Failure::operation(&error.to_string(), LABEL)
}

impl Detector {
    fn session(&self) -> PyResult<Arc<FishAtd>> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("released detector"))
    }
}

#[pymethods]
impl Detector {
    #[staticmethod]
    fn connect(py: Python<'_>, port: u16) -> PyResult<Bound<'_, PyAny>> {
        fork::ensure_unforked()?;
        fork::mark_started();
        runtime::call(py, LABEL, async move {
            let session = FishAtd::connect(port)
                .await
                .map_err(|error| failed(&error))?;
            Ok(Self(Kept::new(Arc::new(session))))
        })
    }

    fn audio<'py>(&self, py: Python<'py>, pcm: &[u8]) -> PyResult<Bound<'py, PyAny>> {
        let session = self.session()?;
        let data = pcm.to_vec();
        runtime::call(py, LABEL, async move {
            session
                .audio(data.into())
                .await
                .map_err(|error| failed(&error))
        })
    }

    fn playing<'py>(&self, py: Python<'py>, value: bool) -> PyResult<Bound<'py, PyAny>> {
        let session = self.session()?;
        runtime::call(py, LABEL, async move {
            session.playing(value).await.map_err(|error| failed(&error))
        })
    }

    fn next_tick<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let session = self.session()?;
        runtime::call(py, LABEL, async move {
            session
                .next_tick()
                .await
                .map_err(|error| failed(&error))?
                .map(|tick| {
                    serde_json::to_string(&tick)
                        .map_err(|e| Failure::operation(&e.to_string(), LABEL))
                })
                .transpose()
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let session = self.session()?;
        runtime::call(py, LABEL, async move {
            session.close().await.map_err(|error| failed(&error))
        })
    }
}
