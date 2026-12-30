//! Wake phrases on PCM frames. Python keeps the frames and the configuration.
use crate::fork::{self, Kept};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
    pybacked::PyBackedStr,
};
use roomkit::voice::{AudioFrame, AudioFrameOptions, WakeWordDetector};
use roomkit_providers_tinyasr::{TinyAsrWakeWordConfig, TinyAsrWakeWordDetector};
use std::path::PathBuf;

#[pyclass(
    frozen,
    name = "_WakeWordDetector",
    module = "roomkit_providers._native"
)]
pub(super) struct Detector(Kept<TinyAsrWakeWordDetector>);

impl Detector {
    fn detector(&self) -> PyResult<&TinyAsrWakeWordDetector> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .ok_or_else(|| PyRuntimeError::new_err("wake word detector released"))
    }
}

#[pymethods]
impl Detector {
    #[new]
    fn new(
        py: Python<'_>,
        directory: PathBuf,
        phrases: Vec<PyBackedStr>,
        max_distance: f64,
        boost: f32,
    ) -> PyResult<Self> {
        fork::ensure_unforked()?;
        fork::mark_started();
        let config = TinyAsrWakeWordConfig {
            max_distance,
            boost,
        };
        let detector = py
            .detach(move || TinyAsrWakeWordDetector::french(directory, &phrases, &config))
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(Self(Kept::new(detector)))
    }

    /// The phrase heard, its confidence and the milliseconds since it began.
    fn process(
        &self,
        py: Python<'_>,
        data: &[u8],
        rate: u32,
        channels: u16,
        width: u16,
        stream: &str,
    ) -> PyResult<Option<(String, Option<f64>, f64)>> {
        let detector = self.detector()?;
        let options = AudioFrameOptions {
            sample_rate: rate,
            channels,
            sample_width: width,
            ..Default::default()
        };
        let frame = AudioFrame::new(data.to_vec().into(), options)
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let heard = py
            .detach(|| detector.process(&frame, stream))
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(heard.map(|heard| (heard.phrase, heard.confidence, heard.elapsed_ms)))
    }

    fn reset(&self, stream: &str) -> PyResult<()> {
        self.detector()?.reset(stream);
        Ok(())
    }

    fn close(&self) -> PyResult<()> {
        self.detector()?.close();
        Ok(())
    }
}
