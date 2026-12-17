//! A native provider per Python voice session. The bridge carries RoomKit
//! callbacks on a bounded queue. Only the asyncio task runs Python handlers.
use crate::{
    errors::{Failure, guarded},
    fork::{self, Kept},
    runtime,
    vendor::key_of,
};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
};
use roomkit::{
    ChannelError,
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceFuture, VoiceSession, VoiceSessionOptions, VoiceSessionState},
};
use roomkit_realtime::{
    ConnectOptions, InjectImageOptions, InjectTextOptions, RealtimeToolArguments,
    RealtimeVoiceProvider, ReconfigureOptions,
};
use serde_json::{Value, json};
use std::sync::{Arc, PoisonError};
use tokio::sync::{Mutex, mpsc};

const LABEL: &str = "realtime voice";
type Backend = Arc<dyn RealtimeVoiceProvider>;
pub(crate) type Factory = Box<dyn Fn() -> Result<Backend, ChannelError> + Send + Sync>;

pub(crate) trait RealtimeVendor {
    const NAME: &'static str;
    fn configure(json: &str, key: Option<String>) -> Result<Factory, String>;
}

pub(crate) struct RealtimeEntry {
    name: &'static str,
    configure: fn(&str, Option<String>) -> Result<Factory, String>,
}

impl RealtimeEntry {
    pub(crate) const fn of<V: RealtimeVendor>() -> Self {
        Self {
            name: V::NAME,
            configure: V::configure,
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
}

#[pymethods]
impl Provider {
    #[new]
    fn new(vendor: &str, config: &str, key: &Bound<'_, PyAny>) -> PyResult<Self> {
        fork::ensure_unforked()?;
        guarded(key.py(), LABEL, || {
            let entry = crate::vendors::REALTIME_VENDORS
                .iter()
                .find(|entry| entry.name == vendor)
                .ok_or_else(|| invalid("unknown realtime voice provider"))?;
            let factory = (entry.configure)(config, key_of(key)?).map_err(invalid)?;
            let provider = factory().map_err(invalid)?;
            Ok(Self {
                factory: Kept::new(factory),
                name: provider.name().to_owned(),
                model: provider.model_name().to_owned(),
                full_duplex: provider.full_duplex(),
            })
        })
    }

    fn info(&self) -> PyResult<(String, String, bool)> {
        fork::ensure_unforked()?;
        Ok((self.name.clone(), self.model.clone(), self.full_duplex))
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
                    events: Mutex::new(events),
                })),
            })
        })
    }
}

// Audio is already PCM. Only the other notifications need a JSON representation.
type Notification = (String, Vec<u8>);

fn notify(tx: &mpsc::Sender<Notification>, value: Value, pcm: Vec<u8>) -> VoiceFuture<'static> {
    let tx = tx.clone();
    Box::pin(async move {
        tx.send((value.to_string(), pcm))
            .await
            .map_err(|_| "voice session closed")?;
        Ok(())
    })
}

fn subscribe(p: &dyn RealtimeVoiceProvider) -> mpsc::Receiver<Notification> {
    let (tx, rx) = mpsc::channel(64);
    macro_rules! callback {
        ($method:ident, || $value:expr) => {{
            let queue = tx.clone();
            p.$method(Arc::new(move |_| notify(&queue, $value, Vec::new())));
        }};
        ($method:ident, |$($arg:ident),*| $value:expr) => {{
            let queue=tx.clone();
            p.$method(Arc::new(move |_, $($arg),*| notify(&queue,$value,Vec::new())));
        }};
    }
    let audio = tx.clone();
    p.on_audio(Arc::new(move |_, data| {
        notify(&audio, json!(["audio"]), data.to_vec())
    }));
    callback!(on_speech_start, || json!(["speech_start"]));
    callback!(on_speech_end, || json!(["speech_end"]));
    callback!(on_response_start, || json!(["response_start"]));
    callback!(on_response_end, || json!(["response_end"]));
    callback!(on_transcription, |text, role, done| json!([
        "transcription",
        text,
        role,
        done
    ]));
    callback!(on_usage, |usage| json!(["usage", usage]));
    callback!(on_tool_call_cancelled, |ids| json!(["cancelled", ids]));
    callback!(on_tool_call, |id, name, args| match args {
        RealtimeToolArguments::Object(obj) => json!(["tool", id, name, obj, false]),
        RealtimeToolArguments::Text(text) => json!(["tool", id, name, text, false]),
        RealtimeToolArguments::Cut(text) => json!(["tool", id, name, text, true]),
    });
    p.on_error(Arc::new(move |s, code, message| {
        let ended = s.state() == VoiceSessionState::Ended;
        let _sent = tx.try_send((
            json!(["error", code, message, ended]).to_string(),
            Vec::new(),
        ));
    }));
    rx
}

struct Call {
    provider: Backend,
    voice: Arc<VoiceSession>,
    events: Mutex<mpsc::Receiver<Notification>>,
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
        runtime::call(py, &self.name, async move {
            let mut events = call.events.lock().await;
            if events.is_empty() && call.voice.state() == VoiceSessionState::Ended {
                return Ok(None);
            }
            Ok(events.recv().await)
        })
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
