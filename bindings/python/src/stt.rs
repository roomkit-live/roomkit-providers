//! Pass complete PCM passages or bounded audio streams to the Rust recognizer on the bridge runtime.
use crate::stream::PythonStream;
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
};
use pyo3::{exceptions::PyRuntimeError, prelude::*};
use roomkit::voice::{AudioChunk, SttAudio, SttProvider};
use roomkit_providers_client::items::{items, next};
use std::sync::Arc;
use tokio::sync::mpsc;

pub(crate) type Builder = fn(&str, Option<String>) -> Result<Arc<dyn SttProvider>, String>;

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
    #[pyo3(signature=(vendor,config,key=None))]
    fn new(py: Python<'_>, vendor: &str, config: &str, key: Option<String>) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let (label, build) = builder(vendor)?;
        fork::mark_started();
        let provider = py
            .detach(|| build(config, key))
            .map_err(PyRuntimeError::new_err)?;
        Ok(Self(Kept::new(provider), label))
    }

    fn streaming_capabilities(&self) -> PyResult<(bool, bool, bool)> {
        let provider = self.provider()?;
        Ok((
            provider.supports_streaming(),
            provider.supports_speech_end(),
            provider.keeps_stream_across_turns(),
        ))
    }

    fn stream(&self, language: Option<String>) -> PyResult<(SttInput, PythonStream)> {
        let provider = Arc::clone(self.provider()?);
        let label = self.1;
        let (tx, mut rx) = mpsc::channel::<AudioChunk>(8);
        let audio = items(move |input| async move {
            while let Some(chunk) = rx.recv().await {
                let last = chunk.is_final;
                input.give(Ok(chunk)).await;
                if last {
                    break;
                }
            }
        });
        let feed = items(move |output| async move {
            let mut results = provider.transcribe_stream(Box::pin(audio), language.as_deref());
            while let Some(result) = next(&mut results).await {
                let event = result
                    .map(|r| {
                        let segments: Vec<_> = r
                            .segments
                            .into_iter()
                            .map(|s| (s.speaker, s.text, s.start_ms, s.end_ms))
                            .collect();
                        serde_json::json!({
                            "text": r.text,
                            "is_final": r.is_final,
                            "is_speech_start": r.is_speech_start,
                            "is_speech_end": r.is_speech_end,
                            "segments": segments
                        })
                        .to_string()
                    })
                    .map_err(|e| Failure::refused(&e.to_string(), label));
                output.give(event).await;
            }
        });
        Ok((
            SttInput(Kept::new(tx)),
            PythonStream::fed(Box::pin(feed), label),
        ))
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

/// Bounded input for a single stream. The output owns the receiving end.
#[pyclass(frozen, name = "_SttInput", module = "roomkit_providers._native")]
pub(super) struct SttInput(Kept<mpsc::Sender<AudioChunk>>);

#[pymethods]
impl SttInput {
    fn send<'py>(
        &self,
        py: Python<'py>,
        pcm: &[u8],
        sample_rate: u32,
        channels: u16,
        format: String,
        is_final: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        fork::ensure_unforked()?;
        let sender = self
            .0
            .get()
            .ok_or_else(|| PyRuntimeError::new_err("the input was released"))?
            .clone();
        let chunk = AudioChunk {
            sample_rate,
            channels,
            format,
            is_final,
            ..AudioChunk::new(pcm.to_vec().into())
        };
        runtime::call(
            py,
            "STT",
            async move { Ok(sender.send(chunk).await.is_ok()) },
        )
    }
}
