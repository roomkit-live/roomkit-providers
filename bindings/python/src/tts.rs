//! Pull speech frames on the bridge runtime. Only ask Python for a text
//! delta when the Rust provider is ready to consume it.
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
    sms_vendor::{Keys, keys_of},
};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
    types::PyDict,
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, TtsProvider, VoiceInfo},
};
use roomkit_providers_client::items::{Items, items, next};
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc};

fn failure(error: ChannelError, label: &str) -> Failure {
    match error.downcast::<roomkit_ai::ProviderError>() {
        Ok(service) => Failure::from(*service),
        Err(other) => Failure::refused(&other.to_string(), label),
    }
}

type Provider = Arc<dyn TtsProvider>;
type Builder = fn(&str, Keys, Option<&str>) -> Result<Provider, String>;

pub(crate) trait TtsVendor {
    const NAME: &'static str;
    fn presets() -> Vec<VoiceInfo> {
        Vec::new()
    }
    fn build(config: &str, keys: Keys, library: Option<&str>) -> Result<Provider, String>;
}

pub(crate) struct TtsEntry {
    name: &'static str,
    build: Builder,
    presets: fn() -> Vec<VoiceInfo>,
}

impl TtsEntry {
    pub(crate) const fn of<V: TtsVendor>() -> Self {
        Self {
            name: V::NAME,
            build: V::build,
            presets: V::presets,
        }
    }
}

#[pyclass(frozen, name = "_Synthesizer", module = "roomkit_providers._native")]
pub(super) struct Synthesizer(Kept<Provider>);

impl Synthesizer {
    fn provider(&self) -> PyResult<&Provider> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .ok_or_else(|| PyRuntimeError::new_err("the synthesizer was released"))
    }
}

#[pymethods]
impl Synthesizer {
    #[staticmethod]
    fn presets(vendor: &str) -> PyResult<String> {
        let entry = crate::vendors::TTS_VENDORS
            .iter()
            .find(|v| v.name == vendor)
            .ok_or_else(|| PyValueError::new_err("unknown speech synthesizer"))?;
        serde_json::to_string(&(entry.presets)()).map_err(|e| PyValueError::new_err(e.to_string()))
    }

    #[new]
    fn new(
        vendor: &str,
        config: &str,
        secrets: &Bound<'_, PyDict>,
        library: Option<&str>,
    ) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let entry = crate::vendors::TTS_VENDORS
            .iter()
            .find(|v| v.name == vendor)
            .ok_or_else(|| PyValueError::new_err("unknown speech synthesizer"))?;
        fork::mark_started();
        Ok(Self(Kept::new(
            (entry.build)(config, keys_of(secrets)?, library).map_err(PyValueError::new_err)?,
        )))
    }

    fn info(&self) -> PyResult<(String, Option<String>, bool, bool)> {
        let tts = self.provider()?;
        Ok((
            tts.name().to_owned(),
            tts.default_voice().map(str::to_owned),
            tts.supports_streaming_input(),
            tts.supports_sentence_synthesis(),
        ))
    }

    fn warmup<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let tts = Arc::clone(self.provider()?);
        runtime::call(py, self.provider()?.name(), async move {
            tts.warmup().await.map_err(|e| failure(e, tts.name()))
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let tts = Arc::clone(self.provider()?);
        runtime::call(py, self.provider()?.name(), async move {
            tts.close().await.map_err(|e| failure(e, tts.name()))
        })
    }

    fn voices<'py>(
        &self,
        py: Python<'py>,
        language: Option<String>,
        gender: Option<String>,
        query: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let tts = Arc::clone(self.provider()?);
        runtime::call(py, self.provider()?.name(), async move {
            let voices = tts
                .list_voices(language.as_deref(), gender.as_deref(), query.as_deref())
                .await
                .map_err(|e| failure(e, tts.name()))?;
            serde_json::to_string(&voices).map_err(|e| Failure::refused(&e.to_string(), tts.name()))
        })
    }

    fn synthesize<'py>(
        &self,
        py: Python<'py>,
        text: String,
        voice: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let tts = Arc::clone(self.provider()?);
        runtime::call(py, self.provider()?.name(), async move {
            let audio = tts
                .synthesize(&text, voice.as_deref())
                .await
                .map_err(|e| failure(e, tts.name()))?;
            Ok((
                audio.url,
                audio.mime_type,
                audio.duration_seconds,
                audio.transcript,
            ))
        })
    }

    fn stream(&self, text: Option<String>, voice: Option<String>) -> PyResult<TtsStream> {
        let tts = Arc::clone(self.provider()?);
        let label = tts.name().to_owned();
        let (tx, mut rx) = mpsc::channel(1);
        let (demand, requested) = mpsc::channel(1);
        let output = items(move |out| async move {
            let mut audio = if let Some(ref text) = text {
                tts.synthesize_stream(text, voice.as_deref(), None)
            } else {
                let input = items(move |input| async move {
                    loop {
                        // The audio stream may produce a frame while Python
                        // waits for this delta. Never share the output slot.
                        if demand.send(()).await.is_err() {
                            break;
                        }
                        let Some(Some(delta)) = rx.recv().await else {
                            break;
                        };
                        input.give(Ok(delta)).await;
                    }
                });
                tts.synthesize_stream_input(Box::pin(input), voice.as_deref(), None)
            };
            while let Some(frame) = next(&mut audio).await {
                out.give(frame).await;
            }
        });
        Ok(TtsStream(
            Kept::new(Arc::new(Mutex::new(Reader { output, requested }))),
            label,
            Kept::new(tx),
        ))
    }
}

struct Reader {
    output: Items<'static, Result<AudioChunk, ChannelError>>,
    requested: mpsc::Receiver<()>,
}

/// Owns the pending stream. Dropping the last reference cancels synthesis.
#[pyclass(frozen, name = "_TtsStream", module = "roomkit_providers._native")]
pub(super) struct TtsStream(
    Kept<Arc<Mutex<Reader>>>,
    String,
    Kept<mpsc::Sender<Option<String>>>,
);

#[pymethods]
impl TtsStream {
    fn supply(&self, delta: Option<String>) -> PyResult<()> {
        fork::ensure_unforked()?;
        self.2
            .get()
            .ok_or_else(|| PyRuntimeError::new_err("speech stream released"))?
            .try_send(delta)
            .map_err(|_| PyRuntimeError::new_err("speech input closed"))
    }

    fn next<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        fork::ensure_unforked()?;
        let reader = Arc::clone(
            self.0
                .get()
                .ok_or_else(|| PyRuntimeError::new_err("speech stream released"))?,
        );
        let label = self.1.clone();
        runtime::call(py, &self.1, async move {
            let mut reader = reader.lock().await;
            let Reader { output, requested } = &mut *reader;
            let f = tokio::select! {
                Some(()) = requested.recv() => return Ok(None),
                frame = next(output) => frame,
            }
            .ok_or_else(|| Failure::refused("missing final speech frame", &label))?
            .map_err(|e| failure(e, &label))?;
            Ok(Some((
                f.data.to_vec(),
                f.sample_rate,
                f.channels,
                f.format,
                f.timestamp_ms,
                f.is_final,
            )))
        })
    }
}
