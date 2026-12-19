//! A native provider per Python voice session. The bridge carries RoomKit
//! callbacks on a bounded queue. Only the asyncio task runs Python handlers.
mod notifications;

use crate::{
    errors::{Failure, guarded},
    fork::{self, Kept},
    runtime,
    sms_vendor::{Keys, keys_of},
};
use notifications::{Notifications, subscribe};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
    types::PyDict,
};
use roomkit::{
    ChannelError,
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceSession, VoiceSessionOptions},
};
use roomkit_realtime::{
    ConnectOptions, InjectImageOptions, InjectTextOptions, RealtimeVoiceProvider,
    ReconfigureOptions,
};
use serde_json::json;
use std::sync::{Arc, PoisonError};

const LABEL: &str = "realtime voice";
type Backend = Arc<dyn RealtimeVoiceProvider>;
pub(crate) type Factory = Box<dyn Fn() -> Result<Backend, ChannelError> + Send + Sync>;

pub(crate) trait RealtimeVendor {
    type Provider: RealtimeVoiceProvider;
    const NAME: &'static str;
    fn configure(json: &str, keys: Keys) -> Result<Factory, String>;
}

pub(crate) struct RealtimeEntry {
    name: &'static str,
    catalog: fn(bool) -> String,
    configure: fn(&str, Keys) -> Result<Factory, String>,
}

impl RealtimeEntry {
    pub(crate) const fn of<V: RealtimeVendor>() -> Self {
        Self {
            name: V::NAME,
            configure: V::configure,
            catalog: |voices| {
                if voices {
                    json!(V::Provider::available_voices()).to_string()
                } else {
                    json!(V::Provider::available_models()).to_string()
                }
            },
        }
    }
}

fn invalid(error: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(error.to_string())
}

#[pyclass(
    frozen,
    name = "_RealtimeProvider",
    module = "roomkit_providers._native"
)]
pub(super) struct Provider {
    factory: Kept<Factory>,
    name: String,
    model: String,
    full_duplex: bool,
    capabilities: (bool, bool, bool),
}

#[pymethods]
impl Provider {
    #[new]
    fn new(vendor: &str, config: &str, secrets: &Bound<'_, PyDict>) -> PyResult<Self> {
        fork::ensure_unforked()?;
        guarded(secrets.py(), LABEL, || {
            let entry = crate::vendors::REALTIME_VENDORS
                .iter()
                .find(|entry| entry.name == vendor)
                .ok_or_else(|| invalid("unknown realtime voice provider"))?;
            let factory = (entry.configure)(config, keys_of(secrets)?).map_err(invalid)?;
            let provider = factory().map_err(invalid)?;
            Ok(Self {
                factory: Kept::new(factory),
                name: provider.name().to_owned(),
                model: provider.model_name().to_owned(),
                full_duplex: provider.full_duplex(),
                capabilities: (
                    provider.supports_integrator_delegation(),
                    provider.supports_tools(),
                    provider.supports_mid_session_reconfigure(),
                ),
            })
        })
    }

    fn info(&self) -> PyResult<(String, String, bool)> {
        fork::ensure_unforked()?;
        Ok((self.name.clone(), self.model.clone(), self.full_duplex))
    }

    #[staticmethod]
    fn catalog(vendor: &str, voices: bool) -> PyResult<String> {
        fork::ensure_unforked()?;
        let entry = crate::vendors::REALTIME_VENDORS
            .iter()
            .find(|entry| entry.name == vendor)
            .ok_or_else(|| invalid("unknown realtime voice provider"))?;
        Ok((entry.catalog)(voices))
    }

    fn capabilities(&self) -> PyResult<(bool, bool, bool)> {
        fork::ensure_unforked()?;
        Ok(self.capabilities)
    }

    fn session(
        &self,
        py: Python<'_>,
        id: String,
        room: String,
        participant: String,
        channel: String,
    ) -> PyResult<Session> {
        fork::ensure_unforked()?;
        guarded(py, LABEL, || {
            let factory = self
                .factory
                .get()
                .ok_or_else(|| PyRuntimeError::new_err("released provider"))?;
            let provider = factory().map_err(invalid)?;
            let voice = VoiceSession::new(
                id,
                RoomId::new(room).map_err(invalid)?,
                ParticipantId::new(participant).map_err(invalid)?,
                ChannelId::new(channel).map_err(invalid)?,
                VoiceSessionOptions::default(),
            );
            fork::mark_started();
            let events = subscribe(provider.as_ref());
            Ok(Session {
                name: self.name.clone(),
                call: Kept::new(Arc::new(Call {
                    provider,
                    voice: Arc::new(voice),
                    events,
                })),
            })
        })
    }
}

struct Call {
    provider: Backend,
    voice: Arc<VoiceSession>,
    events: Arc<Notifications>,
}

#[pyclass(
    frozen,
    name = "_RealtimeSession",
    module = "roomkit_providers._native"
)]
pub(super) struct Session {
    name: String,
    call: Kept<Arc<Call>>,
}

impl Session {
    fn call(&self) -> PyResult<Arc<Call>> {
        fork::ensure_unforked()?;
        self.call
            .get()
            .cloned()
            .ok_or_else(|| PyRuntimeError::new_err("released voice session"))
    }
}

#[pymethods]
impl Session {
    fn connect<'py>(&self, py: Python<'py>, options: &str) -> PyResult<Bound<'py, PyAny>> {
        let call = self.call()?;
        let options: ConnectOptions = serde_json::from_str(options).map_err(invalid)?;
        runtime::call(py, &self.name, async move {
            call.provider
                .connect(Arc::clone(&call.voice), &options)
                .await
                .map_err(|e| Failure::refused(&e.to_string(), call.provider.name()))?;
            let id = call
                .voice
                .provider_session_id
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            Ok(id)
        })
    }
    fn next<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let call = self.call()?;
        runtime::call(py, &self.name, async move { Ok(call.events.next().await) })
    }
    fn audio<'py>(&self, py: Python<'py>, pcm: Vec<u8>) -> PyResult<Bound<'py, PyAny>> {
        let call = self.call()?;
        runtime::call(py, &self.name, async move {
            call.provider
                .send_audio(&call.voice, pcm.into())
                .await
                .map_err(|e| Failure::refused(&e.to_string(), call.provider.name()))
        })
    }
    fn text<'py>(
        &self,
        py: Python<'py>,
        text: String,
        role: String,
        silent: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let call = self.call()?;
        runtime::call(py, &self.name, async move {
            let result = call
                .provider
                .inject_text(&call.voice, &text, &InjectTextOptions { role, silent })
                .await
                .map_err(|e| Failure::refused(&e.to_string(), call.provider.name()))?;
            Ok(json!(result).to_string())
        })
    }
    fn image<'py>(
        &self,
        py: Python<'py>,
        data: Vec<u8>,
        mime_type: String,
        prompt: String,
        silent: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let call = self.call()?;
        let options = InjectImageOptions {
            mime_type,
            prompt,
            silent,
        };
        runtime::call(py, &self.name, async move {
            call.provider
                .inject_image(&call.voice, data.into(), &options)
                .await
                .map_err(|e| Failure::refused(&e.to_string(), call.provider.name()))
        })
    }
    fn delegation_output<'py>(
        &self,
        py: Python<'py>,
        id: String,
        text: String,
        spoken: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let call = self.call()?;
        runtime::call(py, &self.name, async move {
            call.provider
                .submit_delegation_output(&call.voice, &id, &text, spoken)
                .await
                .map_err(|e| Failure::refused(&e.to_string(), call.provider.name()))
        })
    }

    fn result<'py>(
        &self,
        py: Python<'py>,
        id: String,
        output: String,
        is_error: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let call = self.call()?;
        runtime::call(py, &self.name, async move {
            let answer = if is_error {
                call.provider.submit_tool_error(&call.voice, &id, &output)
            } else {
                call.provider.submit_tool_result(&call.voice, &id, &output)
            };
            answer
                .await
                .map_err(|e| Failure::refused(&e.to_string(), call.provider.name()))
        })
    }
    fn reconfigure<'py>(&self, py: Python<'py>, options: &str) -> PyResult<Bound<'py, PyAny>> {
        let call = self.call()?;
        let o: ConnectOptions = serde_json::from_str(options).map_err(invalid)?;
        let patch = ReconfigureOptions {
            system_prompt: o.system_prompt,
            voice: o.voice,
            tools: o.tools,
            temperature: o.temperature,
            provider_config: o.provider_config,
        };
        runtime::call(py, &self.name, async move {
            call.provider
                .reconfigure(Arc::clone(&call.voice), &patch)
                .await
                .map_err(|e| Failure::refused(&e.to_string(), call.provider.name()))
        })
    }
    fn activity_end<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let call = self.call()?;
        runtime::call(py, &self.name, async move {
            call.provider
                .send_activity_end(&call.voice)
                .await
                .map_err(|e| Failure::refused(&e.to_string(), call.provider.name()))
        })
    }
    fn interrupt<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let call = self.call()?;
        runtime::call(py, &self.name, async move {
            call.provider
                .interrupt(&call.voice)
                .await
                .map_err(|e| Failure::refused(&e.to_string(), call.provider.name()))
        })
    }
    fn disconnect<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let call = self.call()?;
        runtime::call(py, &self.name, async move {
            call.events.close();
            call.provider
                .disconnect(&call.voice)
                .await
                .map_err(|e| Failure::refused(&e.to_string(), call.provider.name()))?;
            // Python stops the event receiver before disconnecting. A duration-billed
            // interaction can return its final usage in the hangup acknowledgement.
            Ok(call
                .provider
                .full_duplex()
                .then(|| json!(call.voice.last_usage()).to_string()))
        })
    }
}
