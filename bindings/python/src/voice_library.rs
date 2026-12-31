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
use roomkit_providers_gemini::{
    GeminiVoiceLibrary, GeminiVoiceLibraryConfig, tts::InvalidRecording,
};
use roomkit_providers_qwen::{QwenAudioInputError, QwenVoiceLibrary, QwenVoiceLibraryConfig};
use std::sync::Arc;

#[pyclass(frozen, name = "_VoiceLibrary", module = "roomkit_providers._native")]
pub(super) struct Library(Kept<Arc<dyn VoiceLibrary>>);

fn translate(error: ChannelError, label: &str) -> Failure {
    if error.is::<VoiceConsentError>() {
        return Failure::translated(
            roomkit_ai::ProviderError::new(
                error.to_string(),
                roomkit_ai::ProviderErrorOptions::default(),
            ),
            |py, e| {
                let class = py.import("roomkit")?.getattr("VoiceConsentError")?;
                Ok(PyErr::from_value(class.call1((e.to_string(),))?))
            },
        );
    }
    if error.is::<InvalidRecording>() || error.is::<QwenAudioInputError>() {
        return Failure::translated(
            roomkit_ai::ProviderError::new(
                error.to_string(),
                roomkit_ai::ProviderErrorOptions::default(),
            ),
            |_, e| Ok(PyValueError::new_err(e.to_string())),
        );
    }
    failure(error, label)
}
fn write(voice: &CustomVoice, label: &str) -> Result<String, Failure> {
    serde_json::to_string(voice).map_err(|_| Failure::refused("invalid voice", label))
}
fn open(vendor: &str, config: &str, key: String) -> Result<Arc<dyn VoiceLibrary>, ChannelError> {
    fn settings<'a, T: serde::Deserialize<'a>>(config: &'a str) -> Result<T, ChannelError> {
        serde_json::from_str(config).map_err(|_| "invalid voice library configuration".into())
    }
    Ok(match vendor {
        "gemini" => {
            let mut config: GeminiVoiceLibraryConfig = settings(config)?;
            config.api_key = key;
            Arc::new(GeminiVoiceLibrary::new(&config)?)
        }
        "qwen_audio" => {
            let mut config: QwenVoiceLibraryConfig = settings(config)?;
            config.api_key = key;
            Arc::new(QwenVoiceLibrary::new(&config)?)
        }
        _ => return Err("unknown voice library".into()),
    })
}

impl Library {
    fn instance(&self) -> PyResult<Arc<dyn VoiceLibrary>> {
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
    fn new(vendor: &str, config: &str, secrets: &Bound<'_, PyDict>) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let key = keys_of(secrets)?.remove("api_key").flatten();
        fork::mark_started();
        let library = open(vendor, config, key.unwrap_or_default());
        let library = library.map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(Self(Kept::new(library)))
    }
    fn design<'py>(
        &self,
        py: Python<'py>,
        description: String,
        name: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let lib = self.instance()?;
        runtime::call(py, self.instance()?.name(), async move {
            let label = lib.name();
            let voice = lib
                .design_voice(&description, DesignVoiceOptions { store: true, name })
                .await
                .map_err(|e| translate(e, label))?;
            write(&voice, label)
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
        runtime::call(py, self.instance()?.name(), async move {
            let label = lib.name();
            let voice = lib
                .replicate_voice(
                    VoiceLibraryAudio::Bytes(&sample),
                    VoiceLibraryAudio::Bytes(&consent),
                    DesignVoiceOptions { store, name },
                )
                .await
                .map_err(|e| translate(e, label))?;
            write(&voice, label)
        })
    }
    fn get<'py>(&self, py: Python<'py>, id: String) -> PyResult<Bound<'py, PyAny>> {
        let lib = self.instance()?;
        runtime::call(py, self.instance()?.name(), async move {
            let label = lib.name();
            lib.get_voice(&id)
                .await
                .map_err(|e| translate(e, label))?
                .as_ref()
                .map(|voice| write(voice, label))
                .transpose()
        })
    }
    fn delete<'py>(&self, py: Python<'py>, id: String) -> PyResult<Bound<'py, PyAny>> {
        let lib = self.instance()?;
        runtime::call(py, self.instance()?.name(), async move {
            let label = lib.name();
            lib.delete_voice(&id).await.map_err(|e| translate(e, label))
        })
    }
}
