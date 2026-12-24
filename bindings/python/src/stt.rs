//! Pass complete PCM passages or bounded audio streams to the Rust recognizer on the bridge runtime.
pub(crate) mod recording;
use crate::stream::PythonStream;
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
};
use pyo3::{exceptions::PyRuntimeError, prelude::*};
use pyo3::{exceptions::PyValueError, types::PyDict};
use roomkit::model::AudioContent;
use roomkit::voice::{
    AudioChunk, AudioFrame, AudioFrameOptions, SttAudio, SttProvider, TranscriptionResult,
};
use roomkit_ai::ProviderError;
use roomkit_providers_client::items::{items, next};
use std::error::Error as _;
use std::sync::Arc;
use tokio::sync::mpsc;

pub(crate) type Builder = fn(&str, Option<String>) -> Result<Arc<dyn SttProvider>, String>;

/// A concrete STT backend registered by the native extension.
pub(crate) trait SttVendor {
    const NAME: &'static str;
    const LABEL: &'static str;
    const BUILD: Option<Builder>;
    const RECORDING: Option<recording::RecordingBuilder> = None;
    const INLINE_AUDIO: bool = false;
    const FLUSH_ON_INPUT_ERROR: bool = true;
    const REMOTE_AUDIO: bool = false;
    const LANGUAGES: &'static [&'static str] = &[];

    fn failure(error: &roomkit::ChannelError) -> Failure {
        Failure::refused(&error.to_string(), Self::LABEL)
    }
}

pub(crate) struct SttEntry {
    name: &'static str,
    label: &'static str,
    build: Option<Builder>,
    recording: Option<recording::RecordingBuilder>,
    inline_audio: bool,
    flush_on_input_error: bool,
    remote_audio: bool,
    languages: &'static [&'static str],
    failure: fn(&roomkit::ChannelError) -> Failure,
}

impl SttEntry {
    pub(crate) const fn of<V: SttVendor>() -> Self {
        Self {
            name: V::NAME,
            label: V::LABEL,
            build: V::BUILD,
            recording: V::RECORDING,
            inline_audio: V::INLINE_AUDIO,
            flush_on_input_error: V::FLUSH_ON_INPUT_ERROR,
            remote_audio: V::REMOTE_AUDIO,
            languages: V::LANGUAGES,
            failure: V::failure,
        }
    }
}

fn builder(vendor: &str) -> PyResult<(&'static SttEntry, Builder)> {
    let entry = crate::vendors::STT_VENDORS
        .iter()
        .find(|entry| entry.name == vendor)
        .ok_or_else(|| PyRuntimeError::new_err("unknown speech recognition provider"))?;
    let build = entry.build.ok_or_else(|| {
        PyRuntimeError::new_err(format!(
            "build roomkit-providers with the {vendor} feature to use this recognizer"
        ))
    })?;
    Ok((entry, build))
}

#[pyclass(frozen, module = "roomkit_providers._native")]
pub(super) struct SttRecognizer(Kept<Arc<dyn SttProvider>>, &'static SttEntry);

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

    #[staticmethod]
    fn languages(vendor: &str) -> PyResult<Vec<&'static str>> {
        Ok(builder(vendor)?.0.languages.to_vec())
    }

    #[new]
    #[pyo3(signature=(vendor,config,key=None))]
    fn new(py: Python<'_>, vendor: &str, config: &str, key: Option<String>) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let (entry, build) = builder(vendor)?;
        fork::mark_started();
        let provider = py
            .detach(|| build(config, key))
            .map_err(PyRuntimeError::new_err)?;
        Ok(Self(Kept::new(provider), entry))
    }

    fn streaming_capabilities(&self) -> PyResult<(bool, bool, bool, bool)> {
        let provider = self.provider()?;
        Ok((
            provider.supports_streaming(),
            provider.supports_speech_end(),
            provider.keeps_stream_across_turns(),
            self.1.flush_on_input_error,
        ))
    }

    fn stream(&self, language: Option<String>) -> PyResult<(SttInput, PythonStream)> {
        let provider = Arc::clone(self.provider()?);
        let entry = self.1;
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
                let event = result.map(encode_result).map_err(|e| (entry.failure)(&e));
                output.give(event).await;
            }
        });
        Ok((
            SttInput(Kept::new(tx)),
            PythonStream::fed(Box::pin(feed), entry.label),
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
        let entry = self.1;
        runtime::call(py, entry.label, async move {
            provider.warmup().await.map_err(|e| (entry.failure)(&e))
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let provider = Arc::clone(self.provider()?);
        let entry = self.1;
        runtime::call(py, entry.label, async move {
            provider.close().await.map_err(|e| (entry.failure)(&e))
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
        let chunk = AudioChunk {
            sample_rate,
            channels,
            format,
            ..AudioChunk::new(pcm.to_vec().into())
        };
        self.passage(py, SttAudio::Chunk(chunk), language)
    }

    fn transcribe_frame<'py>(
        &self,
        py: Python<'py>,
        pcm: &[u8],
        sample_rate: u32,
        channels: u16,
        sample_width: u16,
        language: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let frame = AudioFrame::new(
            pcm.to_vec().into(),
            AudioFrameOptions {
                sample_rate,
                channels,
                sample_width,
                ..AudioFrameOptions::default()
            },
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
        self.passage(py, SttAudio::Frame(frame), language)
    }

    fn transcribe_content<'py>(
        &self,
        py: Python<'py>,
        url: String,
        mime_type: String,
        language: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let inline = self.1.inline_audio && url.starts_with("data:");
        let remote =
            self.1.remote_audio && (url.starts_with("https://") || url.starts_with("http://"));
        if !self.1.inline_audio && !self.1.remote_audio {
            return Err(PyValueError::new_err(format!(
                "{} does not take AudioContent, pass decoded PCM",
                self.1.label
            )));
        }
        if !inline && !remote {
            return Err(PyValueError::new_err(if self.1.remote_audio {
                "expected a remote HTTP or HTTPS recording URL"
            } else {
                "expected an inline audio clip supported by the recognizer"
            }));
        }
        let mut audio =
            AudioContent::new(url).map_err(|_| PyValueError::new_err("invalid audio URL"))?;
        audio.mime_type = mime_type;
        self.passage(py, SttAudio::Content(audio), language)
    }
}

impl SttRecognizer {
    fn passage<'py>(
        &self,
        py: Python<'py>,
        audio: SttAudio,
        language: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let provider = Arc::clone(self.provider()?);
        let entry = self.1;
        runtime::call(py, entry.label, async move {
            provider
                .transcribe(audio, language.as_deref())
                .await
                .map(encode_result)
                .map_err(|error| (entry.failure)(&error))
        })
    }
}

// Both paths cross the same boundary. A final can include word timing and
// confidence even when the recognizer never emitted a partial.
fn encode_result(result: TranscriptionResult) -> String {
    let TranscriptionResult {
        text,
        is_final,
        confidence,
        language,
        words,
        is_speech_start,
        segments,
        is_speech_end,
    } = result;
    let segments: Vec<_> = segments
        .into_iter()
        .map(|s| (s.speaker, s.text, s.start_ms, s.end_ms))
        .collect();
    serde_json::json!({
        "text": text, "is_final": is_final, "confidence": confidence,
        "language": language, "words": words,
        "is_speech_start": is_speech_start, "is_speech_end": is_speech_end,
        "segments": segments
    })
    .to_string()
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

/// Service identifiers are separate from the message so callers can classify
/// a failure without interpreting private service text.
#[derive(Debug)]
pub(crate) struct RecognitionFailure {
    code: Option<String>,
    error_type: Option<String>,
    request_id: Option<String>,
}

impl std::fmt::Display for RecognitionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("speech recognition failed")
    }
}

impl std::error::Error for RecognitionFailure {}

impl RecognitionFailure {
    pub(crate) fn invalid_input(error: &dyn std::fmt::Display) -> Failure {
        let failure = ProviderError::new(
            error.to_string(),
            roomkit_ai::ProviderErrorOptions::default(),
        );
        Failure::translated(failure, |_, e| Ok(PyValueError::new_err(e.to_string())))
    }

    pub(crate) fn translate(
        error: ProviderError,
        code: Option<String>,
        error_type: Option<String>,
    ) -> Failure {
        Self::with_request_id(error, code, error_type, None)
    }

    pub(crate) fn with_request_id(
        error: ProviderError,
        code: Option<String>,
        error_type: Option<String>,
        request_id: Option<String>,
    ) -> Failure {
        Failure::translated(
            error.with_source(Self {
                code,
                error_type,
                request_id,
            }),
            Self::raise,
        )
    }

    fn raise(py: Python<'_>, error: &ProviderError) -> PyResult<PyErr> {
        let class = py.import("roomkit_providers.stt")?.getattr("STTError")?;
        let attributes = PyDict::new(py);
        attributes.set_item("provider", &error.provider)?;
        attributes.set_item("retryable", error.retryable)?;
        attributes.set_item("status_code", error.status_code)?;
        if let Some(cause) = error.source().and_then(|e| e.downcast_ref::<Self>()) {
            attributes.set_item("code", &cause.code)?;
            attributes.set_item("error_type", &cause.error_type)?;
            attributes.set_item("request_id", &cause.request_id)?;
        }
        Ok(PyErr::from_value(
            class.call((error.message.as_str(),), Some(&attributes))?,
        ))
    }
}

#[cfg(feature = "testing")]
pub(crate) fn test_settings(
    config: &str,
) -> Result<(String, Option<std::net::SocketAddr>), String> {
    let mut settings: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(config).map_err(|_| "invalid STT test settings")?;
    let peer = settings
        .remove("test_peer")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| "invalid test address")?;
    Ok((serde_json::Value::Object(settings).to_string(), peer))
}
