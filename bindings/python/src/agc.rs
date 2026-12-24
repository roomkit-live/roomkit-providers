//! Adaptive gain on PCM frames. Python keeps timestamps and application metadata.
use crate::fork::{self, Kept};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
    types::PyBytes,
};
use roomkit::voice::{AgcProvider, AudioFrame, AudioFrameOptions};
use roomkit_providers_agc::WebRtcAgcProvider;

#[pyclass(frozen, name = "_GainController", module = "roomkit_providers._native")]
pub(super) struct GainController(Kept<WebRtcAgcProvider>);

impl GainController {
    fn provider(&self) -> PyResult<&WebRtcAgcProvider> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .ok_or_else(|| PyRuntimeError::new_err("gain controller released"))
    }
}

#[pymethods]
impl GainController {
    #[new]
    fn new() -> PyResult<Self> {
        fork::ensure_unforked()?;
        fork::mark_started();
        Ok(Self(Kept::new(WebRtcAgcProvider::default())))
    }

    fn process<'py>(
        &self,
        py: Python<'py>,
        data: &[u8],
        rate: u32,
        channels: u16,
        width: u16,
        stream: &str,
    ) -> PyResult<(Bound<'py, PyBytes>, Option<f64>)> {
        let provider = self.provider()?;
        let frame = AudioFrame::new(
            data.to_vec().into(),
            AudioFrameOptions {
                sample_rate: rate,
                channels,
                sample_width: width,
                ..Default::default()
            },
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let processed = py
            .detach(|| provider.process(&frame, stream))
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let gain = processed
            .metadata
            .get("gain_applied_db")
            .and_then(serde_json::Value::as_f64);
        Ok((PyBytes::new(py, &processed.data), gain))
    }

    fn reset(&self, stream: &str) -> PyResult<()> {
        self.provider()?.reset(stream);
        Ok(())
    }

    fn close(&self) -> PyResult<()> {
        self.provider()?.close();
        Ok(())
    }
}
