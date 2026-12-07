//! Pass complete PCM passages to the Rust recognizer on the bridge runtime.
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
};
use pyo3::{exceptions::PyRuntimeError, prelude::*};
use roomkit::voice::{AudioChunk, SttAudio, SttProvider};
use roomkit_providers_nemotron::ParakeetMultitalkerStt;
use std::{path::PathBuf, sync::Arc};

const LABEL: &str = "ParakeetMultitalkerStt";

#[pyclass(frozen, module = "roomkit_providers._native")]
pub(super) struct ParakeetRecognizer(Kept<Arc<dyn SttProvider>>);

impl ParakeetRecognizer {
    fn provider(&self) -> PyResult<&Arc<dyn SttProvider>> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .ok_or_else(|| PyRuntimeError::new_err("the recognizer was released"))
    }
}

#[pymethods]
impl ParakeetRecognizer {
    #[new]
    fn new(py: Python<'_>, model_dir: PathBuf, diarizer_path: PathBuf) -> PyResult<Self> {
        fork::ensure_unforked()?;
        fork::mark_started();
        let provider = py
            .detach(|| ParakeetMultitalkerStt::new(model_dir, diarizer_path))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        Ok(Self(Kept::new(Arc::new(provider))))
    }

    fn open_session(&self) -> PyResult<Self> {
        self.provider()?
            .open_diarization_session()
            .map(|p| Self(Kept::new(p)))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    fn transcribe<'py>(
        &self,
        py: Python<'py>,
        pcm: &[u8],
        sample_rate: u32,
        channels: u16,
        format: String,
    ) -> PyResult<Bound<'py, PyAny>> {
        let provider = Arc::clone(self.provider()?);
        let chunk = AudioChunk {
            sample_rate,
            channels,
            format,
            ..AudioChunk::new(pcm.to_vec().into())
        };
        runtime::call(py, LABEL, async move {
            let r = provider
                .transcribe(SttAudio::Chunk(chunk), None)
                .await
                .map_err(|e| Failure::refused(&e.to_string(), LABEL))?;
            let segments: Vec<_> = r
                .segments
                .into_iter()
                .map(|s| (s.speaker, s.text, s.start_ms, s.end_ms))
                .collect();
            Ok((r.text, segments))
        })
    }
}
