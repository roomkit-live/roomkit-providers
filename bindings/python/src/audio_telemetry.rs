//! A track on the bridge runtime. Python supplies only its PCM and format.
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_audio_telemetry::{AudioTelemetry, Error};

#[pyclass(frozen, name = "_AudioTelemetry", module = "roomkit_providers._native")]
pub(super) struct Track(Kept<AudioTelemetry>);

impl Track {
    fn provider(&self) -> PyResult<&AudioTelemetry> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .ok_or_else(|| PyRuntimeError::new_err("audio telemetry released"))
    }
}

#[pymethods]
impl Track {
    #[new]
    fn new(
        py: Python<'_>,
        endpoint: &str,
        source: &str,
        track: &str,
        sample_rate: u32,
        offset_ms: u64,
    ) -> PyResult<Self> {
        fork::ensure_unforked()?;
        fork::mark_started();
        let (provider, worker) = py
            .detach(|| AudioTelemetry::prepare(endpoint, source, track, sample_rate, offset_ms))
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        runtime::spawn(worker)?;
        Ok(Self(Kept::new(provider)))
    }

    fn push(&self, data: &[u8], rate: u32, channels: u16, width: u16) -> PyResult<bool> {
        Ok(self.provider()?.push(data, rate, channels, width))
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let provider = self.provider()?.clone();
        runtime::call(py, "audio telemetry", async move {
            provider.close().await.map_err(|error| {
                let options = ProviderErrorOptions {
                    provider: "audio telemetry".to_owned(),
                    status_code: if let Error::Status(code) = error {
                        Some(code)
                    } else {
                        None
                    },
                    ..ProviderErrorOptions::default()
                };
                Failure::from(ProviderError::new(error.to_string(), options))
            })
        })
    }
}
