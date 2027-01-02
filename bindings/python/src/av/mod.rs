//! Voice and combined call transports. Native callbacks only enqueue owned Rust values.
//! The Python event loop delivers them to the SDK and answers admission queries.
mod config;
mod events;
mod realtime;
mod sip;

use crate::{
    errors::Failure,
    fork::{self, Kept},
    runtime,
};
use events::{Event, Queue};
use pyo3::{
    exceptions::{PyRuntimeError, PyValueError},
    prelude::*,
};
use roomkit::{
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    video::{
        AudioVideoBackend, VideoBackend, VideoChunk, VideoChunkOptions, VideoFrame,
        VideoFrameOptions, VideoOutput, VideoSession,
    },
    voice::{AudioChunk, SendDtmfOptions, VoiceBackend, VoiceSession, VoiceSessionState},
};
use roomkit_providers_rtp::sip::SipVoiceBackend;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc};

struct Backend {
    voice: Arc<dyn VoiceBackend>,
    video: Option<Arc<dyn VideoBackend>>,
}
impl Backend {
    fn audio(voice: Arc<dyn VoiceBackend>) -> Arc<Self> {
        Arc::new(Self { voice, video: None })
    }
    fn combined(backend: Arc<dyn AudioVideoBackend>) -> Arc<Self> {
        Arc::new(Self {
            video: Some(backend.video()),
            voice: backend,
        })
    }
    fn video(&self) -> PyResult<Arc<dyn VideoBackend>> {
        self.video
            .clone()
            .ok_or_else(|| invalid("video is disabled"))
    }
}
const LABEL: &str = "RTP";
fn failure(error: impl std::fmt::Display) -> Failure {
    Failure::operation(&error.to_string(), LABEL)
}
fn invalid(error: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(error.to_string())
}
fn get<T>(kept: &Kept<T>) -> PyResult<&T> {
    fork::ensure_unforked()?;
    kept.get()
        .ok_or_else(|| PyRuntimeError::new_err("call transport released"))
}

struct Inner {
    backend: Arc<Backend>,
    control: config::Control,
    queue: Queue,
    events: Arc<Mutex<mpsc::UnboundedReceiver<Event>>>,
}

#[pyclass(frozen, name = "_CallTransport", module = "roomkit_providers._native")]
struct Phone(Kept<Inner>);

pub(super) fn add_classes(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<Call>()?;
    module.add_class::<events::Notification>()?;
    module.add_class::<Phone>()
}

#[derive(Clone)]
struct Leg {
    voice: Arc<VoiceSession>,
    video: Option<Arc<VideoSession>>,
}

impl Leg {
    fn new(backend: &Backend, voice: Arc<VoiceSession>) -> Self {
        let video = backend
            .video
            .as_ref()
            .and_then(|track| track.get_session(&voice.id));
        Self { voice, video }
    }
    fn track(&self) -> PyResult<Arc<VideoSession>> {
        self.video
            .clone()
            .ok_or_else(|| PyRuntimeError::new_err("call has no video"))
    }
}

#[pyclass(frozen, name = "_CallLeg", module = "roomkit_providers._native")]
struct Call(Kept<Leg>);

#[pymethods]
impl Call {
    fn describe(&self) -> PyResult<String> {
        let leg = get(&self.0)?;
        let s = &leg.voice;
        let metadata = s
            .metadata
            .lock()
            .map_err(|_| PyRuntimeError::new_err("call metadata unavailable"))?;
        Ok(json!({"id":s.id,"room_id":s.room_id,"participant_id":s.participant_id,"channel_id":s.channel_id,
        "metadata":*metadata,"video":leg.video.as_ref().map(|v|&v.metadata)}).to_string())
    }
    fn loss(&self) -> PyResult<(u64, u64)> {
        let leg = get(&self.0)?;
        let metadata = leg
            .voice
            .metadata
            .lock()
            .map_err(|_| PyRuntimeError::new_err("call metadata unavailable"))?;
        let count = |key: &str| {
            metadata
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_default()
        };
        Ok((count("packets_lost"), count("concealed_frames")))
    }
    fn ended(&self) -> PyResult<bool> {
        Ok(get(&self.0)?.voice.state() == VoiceSessionState::Ended)
    }
    fn same(&self, other: &Self) -> PyResult<bool> {
        Ok(Arc::ptr_eq(&get(&self.0)?.voice, &get(&other.0)?.voice))
    }
}

#[pymethods]
impl Phone {
    #[new]
    fn new(kind: &str, options: &str) -> PyResult<Self> {
        fork::ensure_unforked()?;
        let (backend, control) = config::make(kind, options)?;
        Ok(Self::wrap(backend, control))
    }
    fn receive<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let events = Arc::clone(&get(&self.0)?.events);
        runtime::call(py, LABEL, async move {
            let mut events = events.lock().await;
            while let Some(event) = events.recv().await {
                if let Event::Barrier(ack) = event {
                    let _ = ack.send(());
                } else {
                    return Ok(Some(events::Notification(Kept::new(event))));
                }
            }
            Ok(None)
        })
    }
    fn connect<'py>(
        &self,
        py: Python<'py>,
        room: &str,
        participant: &str,
        channel: &str,
        metadata: &str,
        ports: (Option<u16>, Option<u16>),
    ) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(&get(&self.0)?.backend);
        let config::Control::Rtp(phone) = &get(&self.0)?.control else {
            return Err(invalid("SIP requires an invitation"));
        };
        let phone = Arc::clone(phone);
        let room = RoomId::new(room).map_err(invalid)?;
        let participant = ParticipantId::new(participant).map_err(invalid)?;
        let channel = ChannelId::new(channel).map_err(invalid)?;
        let attributes: Metadata = serde_json::from_str(metadata).map_err(invalid)?;
        runtime::call(py, LABEL, async move {
            let session = phone
                .connect_with_ports(&room, &participant, &channel, attributes, ports)
                .await
                .map_err(failure)?;
            Ok(Call(Kept::new(Leg::new(&backend, session))))
        })
    }
    #[pyo3(signature=(call,reason=None))]
    fn disconnect<'py>(
        &self,
        py: Python<'py>,
        call: &Call,
        reason: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(&get(&self.0)?.backend);
        let session = Arc::clone(&get(&call.0)?.voice);
        let sip = get(&self.0)?.sip().ok();
        runtime::call(py, LABEL, async move {
            if let Some(sip) = sip {
                return sip
                    .disconnect_with_reason(&session, reason)
                    .await
                    .map_err(failure);
            }
            backend.voice.disconnect(&session).await.map_err(failure)
        })
    }
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        get(&self.0)?.queue.stop();
        let backend = Arc::clone(&get(&self.0)?.backend);
        runtime::call(py, LABEL, async move {
            backend.voice.close().await.map_err(failure)
        })
    }
    fn audio(&self, call: &Call, data: &[u8]) -> PyResult<()> {
        Arc::clone(&get(&self.0)?.backend.voice)
            .send_audio_sync(
                Arc::clone(&get(&call.0)?.voice),
                AudioChunk::new(data.to_vec().into()),
            )
            .map_err(invalid)
    }
    fn digit(&self, call: &Call, digit: char, duration_ms: u32) -> PyResult<()> {
        get(&self.0)?
            .backend
            .voice
            .send_dtmf(&get(&call.0)?.voice, digit, SendDtmfOptions { duration_ms })
            .map_err(invalid)
    }
    fn frame(
        &self,
        call: &Call,
        data: &[u8],
        keyframe: bool,
        timestamp_ms: Option<f64>,
    ) -> PyResult<()> {
        let track = get(&call.0)?.track()?;
        let frame = VideoFrame::new(
            data.to_vec().into(),
            VideoFrameOptions {
                timestamp_ms,
                keyframe,
                ..Default::default()
            },
        )
        .map_err(invalid)?;
        get(&self.0)?.backend.video()?.send_video_sync(track, frame);
        Ok(())
    }
    fn send<'py>(
        &self,
        py: Python<'py>,
        call: &Call,
        data: &[u8],
        keyframe: bool,
        timestamp_ms: Option<f64>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let video = get(&self.0)?.backend.video()?;
        let track = get(&call.0)?.track()?;
        let chunk = VideoChunk::new(
            data.to_vec().into(),
            VideoChunkOptions {
                timestamp_ms,
                keyframe,
                ..Default::default()
            },
        )
        .map_err(invalid)?;
        runtime::call(py, LABEL, async move {
            let stream = futures_util::stream::iter([Ok(chunk)]);
            video
                .send_video(&track, VideoOutput::Stream(Box::pin(stream)))
                .await
                .map_err(failure)
        })
    }
    fn keyframe(&self, call: &Call) -> PyResult<()> {
        get(&self.0)?
            .backend
            .video()?
            .request_keyframe(get(&call.0)?.track()?.as_ref());
        Ok(())
    }
    fn passthrough(&self, id: &str, enabled: bool) -> PyResult<()> {
        get(&self.0)?
            .backend
            .video()?
            .set_video_passthrough(id, enabled);
        Ok(())
    }

    fn realtime(&self) -> PyResult<Self> {
        let sip = get(&self.0)?.sip()?;
        let backend = roomkit_providers_rtp::sip::SipRealtimeTransport::new(sip);
        Ok(Self::wrap(
            Backend::audio(Arc::new(backend)),
            config::Control::Realtime,
        ))
    }
    fn accept<'py>(
        &self,
        py: Python<'py>,
        call: &Call,
        ids: (String, &str, &str, &str),
    ) -> PyResult<Bound<'py, PyAny>> {
        get(&self.0)?.accept(py, call, ids)
    }
    fn play<'py>(
        &self,
        py: Python<'py>,
        call: &Call,
        data: Vec<u8>,
    ) -> PyResult<Bound<'py, PyAny>> {
        get(&self.0)?.play(py, call, data)
    }
    fn playing(&self, call: &Call) -> PyResult<bool> {
        Ok(get(&self.0)?.backend.voice.is_playing(&get(&call.0)?.voice))
    }
    fn interrupt(&self, call: &Call) -> PyResult<()> {
        get(&self.0)?.backend.voice.interrupt(&get(&call.0)?.voice);
        Ok(())
    }
    fn finish(&self, call: &Call) -> PyResult<()> {
        get(&self.0)?
            .backend
            .voice
            .end_of_response(&get(&call.0)?.voice);
        Ok(())
    }
    fn wait<'py>(&self, py: Python<'py>, call: &Call) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(&get(&self.0)?.backend.voice);
        let session = Arc::clone(&get(&call.0)?.voice);
        let inner = get(&self.0)?;
        let flush = matches!(inner.control, config::Control::Realtime).then(|| inner.queue.clone());
        runtime::call(py, LABEL, async move {
            if !backend.wait_playback(&session).await.map_err(failure)? {
                return Ok(false);
            }
            Ok(match flush {
                Some(queue) => queue.flush().await,
                None => true,
            })
        })
    }
    fn configure(&self, auth: bool, filter: bool) -> PyResult<()> {
        get(&self.0)?.configure(auth, filter)
    }
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        get(&self.0)?.start(py)
    }
    fn dial<'py>(&self, py: Python<'py>, raw: &str) -> PyResult<Bound<'py, PyAny>> {
        get(&self.0)?.dial(py, raw)
    }
    fn register<'py>(
        &self,
        py: Python<'py>,
        addr: (&str, u16),
        username: String,
        password: String,
        domain: Option<String>,
        expires: u32,
    ) -> PyResult<Bound<'py, PyAny>> {
        get(&self.0)?.register(py, addr, username, password, domain, expires)
    }
    fn transfer<'py>(
        &self,
        py: Python<'py>,
        call: &Call,
        target: String,
        seconds: f64,
    ) -> PyResult<Bound<'py, PyAny>> {
        get(&self.0)?.transfer(py, call, target, seconds)
    }
}

impl Phone {
    fn wrap(backend: Arc<Backend>, control: config::Control) -> Self {
        let (queue, events) = Queue::listen(&backend, &control);
        fork::mark_started();
        Self(Kept::new(Inner {
            backend,
            control,
            queue,
            events: Arc::new(Mutex::new(events)),
        }))
    }
}
