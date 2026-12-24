//! Transcribe a whole recording and retain the provider's word and turn timing.
use super::{SttEntry, builder};
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
};
use pyo3::{
    exceptions::{PyFileNotFoundError, PyRuntimeError, PyValueError},
    prelude::*,
};
use roomkit::{
    model::AudioContent,
    voice::{AudioChunk, SttAudio, VoiceFuture},
};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use std::{path::PathBuf, sync::Arc};

pub(crate) enum Source {
    Path(PathBuf),
    Audio(SttAudio),
}

pub(crate) trait Recognizer: Send + Sync {
    fn recognize(&self, source: Source) -> VoiceFuture<'_, String>;
}
pub(crate) type RecordingBuilder = fn(&str, Option<String>) -> Result<Arc<dyn Recognizer>, String>;

#[pyclass(frozen, module = "roomkit_providers._native")]
pub(crate) struct RecordingRecognizer(Kept<Arc<dyn Recognizer>>, &'static SttEntry);
#[pymethods]
impl RecordingRecognizer {
    #[new]
    fn new(py: Python<'_>, vendor: &str, config: &str, key: String) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let (entry, _) = builder(vendor)?;
        let build = entry
            .recording
            .ok_or_else(|| PyValueError::new_err("recordings unsupported"))?;
        fork::mark_started();
        let provider = py
            .detach(|| build(config, Some(key)))
            .map_err(PyValueError::new_err)?;
        Ok(Self(Kept::new(provider), entry))
    }
    fn path<'py>(&self, py: Python<'py>, path: PathBuf) -> PyResult<Bound<'py, PyAny>> {
        self.transcribe(py, Source::Path(path))
    }
    fn uri<'py>(&self, py: Python<'py>, url: String, mime: String) -> PyResult<Bound<'py, PyAny>> {
        let mut content =
            AudioContent::new(url).map_err(|_| PyValueError::new_err("invalid audio URL"))?;
        content.mime_type = mime;
        self.transcribe(py, Source::Audio(SttAudio::Content(content)))
    }
    fn pcm<'py>(
        &self,
        py: Python<'py>,
        data: &[u8],
        sample_rate: u32,
        channels: u16,
    ) -> PyResult<Bound<'py, PyAny>> {
        let chunk = AudioChunk {
            sample_rate,
            channels,
            ..AudioChunk::new(data.to_vec().into())
        };
        self.transcribe(py, Source::Audio(SttAudio::Chunk(chunk)))
    }
}
impl RecordingRecognizer {
    fn transcribe<'py>(&self, py: Python<'py>, source: Source) -> PyResult<Bound<'py, PyAny>> {
        fork::ensure_unforked()?;
        let provider = Arc::clone(
            self.0
                .get()
                .ok_or_else(|| PyRuntimeError::new_err("recognizer released"))?,
        );
        let entry = self.1;
        runtime::call(py, entry.label, async move {
            provider.recognize(source).await.map_err(|e| {
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                {
                    let err = ProviderError::new(
                        "No such recording",
                        ProviderErrorOptions {
                            provider: entry.label.into(),
                            ..Default::default()
                        },
                    );
                    return Failure::translated(err, |_, _| {
                        Ok(PyFileNotFoundError::new_err("No such recording"))
                    });
                }
                (entry.failure)(&e)
            })
        })
    }
}
