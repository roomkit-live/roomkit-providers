//! One native voice library per Python instance. Never retain recordings.
use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
    sms_vendor::keys_of,
    tts::failure,
};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
    types::PyDict,
};
use roomkit::{
    ChannelError,
    voice::{CustomVoice, DesignVoiceOptions, VoiceConsentError, VoiceLibrary, VoiceLibraryAudio},
};
use roomkit_providers_gemini::{GeminiVoiceLibrary, GeminiVoiceLibraryConfig};
use std::sync::Arc;

const LABEL: &str = "GeminiVoiceLibrary";

#[pyclass(
    frozen,
    name = "_GeminiVoiceLibrary",
    module = "roomkit_providers._native"
)]
pub(super) struct Library(Kept<Arc<GeminiVoiceLibrary>>);

fn translate(error: ChannelError) -> Failure {
    if error.is::<VoiceConsentError>() {
        return Failure::translated(
            roomkit_ai::ProviderError::new(
                error.to_string(),
                roomkit_ai::ProviderErrorOptions::default(),
            ),
            |py, e| {
                let class = py
                    .import("roomkit.voice.tts.library")?
                    .getattr("VoiceConsentError")?;
                Ok(PyErr::from_value(class.call1((e.to_string(),))?))
            },
        );
    }
    if error.is::<roomkit_providers_gemini::tts::InvalidRecording>() {
        return Failure::translated(
            roomkit_ai::ProviderError::new(
                error.to_string(),
                roomkit_ai::ProviderErrorOptions::default(),
            ),
            |_, e| Ok(PyValueError::new_err(e.to_string())),
        );
    }
    failure(error, LABEL)
}
fn write(voice: &CustomVoice) -> Result<String, Failure> {
    serde_json::to_string(voice).map_err(|_| Failure::refused("invalid voice", LABEL))
}
impl Library {
    fn instance(&self) -> PyResult<Arc<GeminiVoiceLibrary>> {
        fork::ensure_unforked()?;
        self.0
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("voice library released"))
    }
}
#[pymethods]
impl Library {
    #[new]
    fn new(config: &str, secrets: &Bound<'_, PyDict>) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let mut config: GeminiVoiceLibraryConfig = serde_json::from_str(config)
            .map_err(|_| PyValueError::new_err("invalid voice library configuration"))?;
        config.api_key = keys_of(secrets)?
            .remove("api_key")
            .flatten()
            .unwrap_or_default();
        fork::mark_started();
        let lib =
            GeminiVoiceLibrary::new(&config).map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(Self(Kept::new(Arc::new(lib))))
    }
    fn design<'py>(
        &self,
        py: Python<'py>,
        description: String,
        name: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let lib = self.instance()?;
        runtime::call(py, LABEL, async move {
            let voice = lib
                .design_voice(&description, DesignVoiceOptions { store: true, name })
                .await
                .map_err(translate)?;
            write(&voice)
        })
    }
    fn replicate<'py>(
        &self,
        py: Python<'py>,
        sample: Vec<u8>,
        consent: Vec<u8>,
        store: bool,
        name: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let lib = self.instance()?;
        runtime::call(py, LABEL, async move {
            let voice = lib
                .replicate_voice(
                    VoiceLibraryAudio::Bytes(&sample),
                    VoiceLibraryAudio::Bytes(&consent),
                    DesignVoiceOptions { store, name },
                )
                .await
                .map_err(translate)?;
            write(&voice)
        })
    }
    fn get<'py>(&self, py: Python<'py>, id: String) -> PyResult<Bound<'py, PyAny>> {
        let lib = self.instance()?;
        runtime::call(py, LABEL, async move {
            lib.get_voice(&id)
                .await
                .map_err(translate)?
                .as_ref()
                .map(write)
                .transpose()
        })
    }
    fn delete<'py>(&self, py: Python<'py>, id: String) -> PyResult<Bound<'py, PyAny>> {
        let lib = self.instance()?;
        runtime::call(py, LABEL, async move {
            lib.delete_voice(&id).await.map_err(translate)
        })
    }
}
