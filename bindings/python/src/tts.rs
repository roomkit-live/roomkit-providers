//! Pull speech frames on the bridge runtime. Only ask Python for a text
//! delta when the Rust provider is ready to consume it.
use crate::tts_input::{line, lines};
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
use std::collections::BTreeMap;
type Voices = BTreeMap<String, String>;
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc};

pub(crate) fn failure(error: ChannelError, label: &str) -> Failure {
    if let Some(err) = error.downcast_ref::<reqwest::Error>() {
        return transport_failure(label, err.status(), err.is_connect() || err.is_timeout());
    }
    if let Some(err) = error.downcast_ref::<roomkit_providers_client::realtime::UpgradeRefusal>() {
        return transport_failure(label, Some(err.status), false);
    }
    match error.downcast::<roomkit_ai::ProviderError>() {
        Ok(service) => Failure::from(*service),
        Err(other) => Failure::refused(&other.to_string(), label),
    }
}

fn transport_failure(label: &str, status: Option<reqwest::StatusCode>, transient: bool) -> Failure {
    let retryable = transient || status.is_some_and(|s| s.is_server_error() || s.as_u16() == 429);
    Failure::from(roomkit_ai::ProviderError::new(
        format!("{label} transport failed"),
        roomkit_ai::ProviderErrorOptions {
            provider: label.to_owned(),
            status_code: status.map(|s| s.as_u16()),
            retryable,
            ..Default::default()
        },
    ))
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

    fn context_level(&self) -> PyResult<String> {
        serde_json::to_value(self.provider()?.context_level())
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or_else(|| PyValueError::new_err("invalid context level"))
    }

    fn release_context(&self, id: &str) -> PyResult<()> {
        self.provider()?.release_context(id);
        Ok(())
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

    fn dialogue_info(&self) -> PyResult<(usize, bool)> {
        let tts = self.provider()?;
        Ok((
            tts.max_dialogue_speakers(),
            tts.supports_dialogue_streaming(),
        ))
    }
    fn dialogue<'py>(
        &self,
        py: Python<'py>,
        script: &str,
        voices: Voices,
    ) -> PyResult<Bound<'py, PyAny>> {
        let tts = Arc::clone(self.provider()?);
        let turns = lines(script).map_err(|_| PyValueError::new_err("invalid dialogue"))?;
        runtime::call(py, self.provider()?.name(), async move {
            let audio = tts
                .synthesize_dialogue(&turns, &voices)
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

    fn stream(
        &self,
        text: Option<String>,
        voice: Option<String>,
        context: Option<&str>,
        voices: Option<Voices>,
    ) -> PyResult<TtsStream> {
        let context = context
            .map(crate::tts_input::context)
            .transpose()
            .map_err(|_| PyValueError::new_err("invalid TTS context"))?;
        let tts = Arc::clone(self.provider()?);
        let label = tts.name().to_owned();
        let (feed, input) = Feed::open();
        let script = if voices.is_some() {
            text.as_deref()
                .map(lines)
                .transpose()
                .map_err(|_| PyValueError::new_err("invalid dialogue"))?
        } else {
            None
        };
        let output = items(move |out| async move {
            let mut audio = match (voices.as_ref(), script.as_deref(), text.as_deref()) {
                (Some(cast), Some(turns), _) => tts.synthesize_dialogue_stream(turns, cast),
                (Some(cast), None, _) => {
                    tts.synthesize_dialogue_stream_input(Box::pin(turns(input)), cast)
                }
                (None, _, Some(words)) => {
                    tts.synthesize_stream(words, voice.as_deref(), context.as_ref())
                }
                (None, _, None) => {
                    tts.synthesize_stream_input(Box::pin(input), voice.as_deref(), context.as_ref())
                }
            };
            while let Some(frame) = next(&mut audio).await {
                out.give(frame.map(|f| (f, None))).await;
            }
        });
        Ok(feed.stream(label, output))
    }

    #[staticmethod]
    fn gradium_events(
        config: &str,
        secrets: &Bound<'_, PyDict>,
        voices: Voices,
        separate: bool,
    ) -> PyResult<TtsStream> {
        fork::ensure_unforked()?;
        let provider = crate::vendors::gradium_tts::build(config, keys_of(secrets)?)
            .map_err(PyValueError::new_err)?;
        let (feed, input) = Feed::open();
        let output = items(move |out| async move {
            let mut events = provider.dialogue_events(Box::pin(turns(input)), &voices, separate);
            while let Some(event) = next(&mut events).await {
                out.give(event.map(|e| {
                    let info = (e.speaker, e.start_s, e.stop_s, e.text);
                    (
                        e.audio
                            .unwrap_or_else(|| AudioChunk::new(Vec::new().into())),
                        Some(info),
                    )
                }))
                .await;
            }
            let mut end = AudioChunk::new(Vec::new().into());
            end.is_final = true;
            out.give(Ok((end, None))).await;
        });
        Ok(feed.stream("GradiumTTS".into(), output))
    }
}

type Metadata = (Option<String>, Option<f64>, Option<f64>, Option<String>);
type Packets = Items<'static, Result<(AudioChunk, Option<Metadata>), ChannelError>>;
type Deltas = Items<'static, Result<String, ChannelError>>;
struct Feed {
    tx: mpsc::Sender<Option<String>>,
    requested: mpsc::Receiver<()>,
}
impl Feed {
    fn open() -> (Self, Deltas) {
        let (tx, mut rx) = mpsc::channel(1);
        let (demand, requested) = mpsc::channel(1);
        let input = items(move |input| async move {
            // The socket may produce output while the application awaits input.
            while demand.send(()).await.is_ok() {
                let Some(Some(delta)) = rx.recv().await else {
                    break;
                };
                input.give(Ok(delta)).await;
            }
        });
        (Self { tx, requested }, input)
    }
    fn stream(self, label: String, output: Packets) -> TtsStream {
        TtsStream(
            Kept::new(Arc::new(Mutex::new(Reader {
                output,
                requested: self.requested,
            }))),
            label,
            Kept::new(self.tx),
        )
    }
}
fn turns(mut input: Deltas) -> Items<'static, Result<roomkit::voice::DialogueTurn, ChannelError>> {
    items(move |out| async move {
        while let Some(row) = next(&mut input).await {
            out.give(row.and_then(|s| line(&s))).await;
        }
    })
}

struct Reader {
    output: Packets,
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
            let (f, metadata) = tokio::select! {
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
                metadata,
            )))
        })
    }
}
