//! Pass complete PCM passages to the Rust recognizer on the bridge runtime.
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
};
use pyo3::{exceptions::PyRuntimeError, prelude::*};
use roomkit::voice::{AudioChunk, SttAudio, SttProvider};
use std::sync::Arc;

pub(crate) type Builder = fn(&str) -> Result<Arc<dyn SttProvider>, String>;

/// A concrete STT backend registered by the native extension.
pub(crate) trait SttVendor {
    const NAME: &'static str;
    const LABEL: &'static str;
    const BUILD: Option<Builder>;
}

pub(crate) struct SttEntry {
    name: &'static str,
    label: &'static str,
    build: Option<Builder>,
}

impl SttEntry {
    pub(crate) const fn of<V: SttVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            build: V::BUILD,
        }
    }
}

fn builder(vendor: &str) -> PyResult<(&'static str, Builder)> {
    let entry = crate::vendors::STT_VENDORS
        .iter()
        .find(|entry| entry.name == vendor)
        .ok_or_else(|| PyRuntimeError::new_err("unknown speech recognition provider"))?;
    let build = entry.build.ok_or_else(|| {
        PyRuntimeError::new_err(format!(
            "build roomkit-providers with the {vendor} feature to use this recognizer"
        ))
    })?;
    Ok((entry.label, build))
}

#[pyclass(frozen, module = "roomkit_providers._native")]
pub(super) struct SttRecognizer(Kept<Arc<dyn SttProvider>>, &'static str);

impl SttRecognizer {
    fn provider(&self) -> PyResult<&Arc<dyn SttProvider>> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .ok_or_else(|| PyRuntimeError::new_err("the recognizer was released"))
    }
}

#[pymethods]
impl SttRecognizer {
    #[staticmethod]
    fn require(vendor: &str) -> PyResult<()> {
        builder(vendor).map(|_| ())
    }

    #[new]
    fn new(py: Python<'_>, vendor: &str, config: &str) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let (label, build) = builder(vendor)?;
        fork::mark_started();
        let provider = py
            .detach(|| build(config))
            .map_err(PyRuntimeError::new_err)?;
        Ok(Self(Kept::new(provider), label))
    }

    fn capabilities(&self) -> PyResult<(bool, bool, bool, bool)> {
        let provider = self.provider()?;
        Ok((
            provider.supports_diarization(),
            provider.supports_segmented_diarization(),
            provider.supports_language_override(),
            provider.supports_batch_previews(),
        ))
    }

    fn warmup<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let provider = Arc::clone(self.provider()?);
        let label = self.1;
        runtime::call(py, label, async move {
            provider
                .warmup()
                .await
                .map_err(|e| Failure::refused(&e.to_string(), label))
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let provider = Arc::clone(self.provider()?);
        let label = self.1;
        runtime::call(py, label, async move {
            provider
                .close()
                .await
                .map_err(|e| Failure::refused(&e.to_string(), label))
        })
    }

    fn open_session(&self) -> PyResult<Self> {
        self.provider()?
            .open_diarization_session()
            .map(|p| Self(Kept::new(p), self.1))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))
    }

    fn transcribe<'py>(
        &self,
        py: Python<'py>,
        pcm: &[u8],
        sample_rate: u32,
        channels: u16,
        format: String,
        language: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let provider = Arc::clone(self.provider()?);
        let chunk = AudioChunk {
            sample_rate,
            channels,
            format,
            ..AudioChunk::new(pcm.to_vec().into())
        };
        let label = self.1;
        runtime::call(py, label, async move {
            let r = provider
                .transcribe(SttAudio::Chunk(chunk), language.as_deref())
                .await
                .map_err(|e| Failure::refused(&e.to_string(), label))?;
            let segments: Vec<_> = r
                .segments
                .into_iter()
                .map(|s| (s.speaker, s.text, s.start_ms, s.end_ms))
                .collect();
            Ok((r.text, segments))
        })
    }
}
