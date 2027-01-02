//! Bound the number of media frames held while the event loop is busy.
//! Control events never compete for these slots.
use super::{Backend, Call, Leg, get};
use crate::fork::Kept;
use pyo3::{exceptions::PyRuntimeError, prelude::*, types::PyBytes};
use roomkit::{
    video::{VideoFrame, VideoSession},
    voice::VoiceSession,
};
use std::sync::{Arc, Mutex};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

type Rejection = Option<(u16, String)>;
pub(super) enum Event {
    Ready(Leg),
    End(Arc<VoiceSession>),
    Audio(Arc<VoiceSession>, Vec<u8>, OwnedSemaphorePermit),
    Video(Arc<VideoSession>, VideoFrame, OwnedSemaphorePermit),
    Digit(Arc<VoiceSession>, String, f64),
    Secret(String, Mutex<Option<oneshot::Sender<Option<String>>>>),
    Invite(
        String,
        u16,
        Vec<u8>,
        Mutex<Option<oneshot::Sender<Rejection>>>,
    ),
}

#[derive(Clone)]
pub(super) struct Queue {
    tx: mpsc::UnboundedSender<Event>,
    slots: Arc<Semaphore>,
}
impl Queue {
    pub(super) fn listen(backend: &Backend, sip: bool) -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let queue = Self {
            tx,
            slots: Arc::new(Semaphore::new(128)),
        };
        if sip {
            let ready = queue.clone();
            let owner = Arc::downgrade(backend);
            drop(backend.on_session_ready(Arc::new(move |s| {
                if let Some(owner) = owner.upgrade() {
                    drop(ready.tx.send(Event::Ready(Leg::new(&owner, s))));
                }
            })));
            let end = queue.clone();
            drop(
                backend.on_client_disconnected(Arc::new(move |s| drop(end.tx.send(Event::End(s))))),
            );
        }
        let audio = queue.clone();
        drop(backend.on_audio_received(Arc::new(move |s, data| {
            if let Ok(slot) = Arc::clone(&audio.slots).try_acquire_owned() {
                drop(audio.tx.send(Event::Audio(s, data.to_vec(), slot)));
            }
            Box::pin(std::future::ready(Ok(())))
        })));
        let digits = queue.clone();
        drop(backend.on_dtmf_received(Arc::new(move |s, d| {
            drop(digits.tx.send(Event::Digit(s, d.digit, d.duration_ms)));
        })));
        let video = queue.clone();
        backend.video().on_video_received(Arc::new(move |s, frame| {
            if let Ok(slot) = Arc::clone(&video.slots).try_acquire_owned() {
                drop(video.tx.send(Event::Video(s, frame, slot)));
            }
        }));
        (queue, rx)
    }
    pub(super) fn resolver(&self) -> roomkit_providers_rtp::sip::AsyncAuthResolver {
        let queue = self.clone();
        Arc::new(move |user| {
            let (tx, rx) = oneshot::channel();
            drop(queue.tx.send(Event::Secret(user, Mutex::new(Some(tx)))));
            Box::pin(async move { Ok(rx.await?) })
        })
    }
    pub(super) fn filter(&self) -> roomkit_providers_rtp::sip::InviteFilter {
        let queue = self.clone();
        Arc::new(move |peer, bytes| {
            let (tx, rx) = oneshot::channel();
            drop(queue.tx.send(Event::Invite(
                peer.ip().to_string(),
                peer.port(),
                bytes,
                Mutex::new(Some(tx)),
            )));
            Box::pin(async move { Ok(rx.await?) })
        })
    }
}

#[pyclass(frozen, name = "_CallEvent", module = "roomkit_providers._native")]
pub(super) struct Notification(pub(super) Kept<Event>);

#[pymethods]
impl Notification {
    fn kind(&self) -> PyResult<&'static str> {
        Ok(match get(&self.0)? {
            Event::Ready(_) => "ready",
            Event::End(_) => "ended",
            Event::Audio(..) => "audio",
            Event::Video(..) => "video",
            Event::Digit(..) => "digit",
            Event::Secret(..) => "resolve",
            Event::Invite(..) => "invite",
        })
    }
    fn call(&self) -> PyResult<Call> {
        if let Event::Ready(leg) = get(&self.0)? {
            return Ok(Call(Kept::new(leg.clone())));
        }
        Err(PyRuntimeError::new_err("not a ready call"))
    }
    fn id(&self) -> PyResult<&str> {
        Ok(match get(&self.0)? {
            Event::Ready(leg) => &leg.voice.id,
            Event::End(s) | Event::Audio(s, ..) | Event::Digit(s, ..) => &s.id,
            Event::Video(s, ..) => &s.id,
            Event::Secret(user, _) => user,
            Event::Invite(..) => "",
        })
    }
    fn belongs(&self, call: &Call) -> PyResult<bool> {
        let leg = get(&call.0)?;
        Ok(match get(&self.0)? {
            Event::End(s) | Event::Audio(s, ..) | Event::Digit(s, ..) => Arc::ptr_eq(s, &leg.voice),
            Event::Video(s, ..) => leg
                .video
                .as_ref()
                .is_some_and(|track| Arc::ptr_eq(s, track)),
            Event::Ready(_) | Event::Secret(..) | Event::Invite(..) => false,
        })
    }
    fn data<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyBytes>> {
        let data = match get(&self.0)? {
            Event::Audio(_, bytes, _permit) => bytes.as_slice(),
            Event::Invite(_, _, bytes, _) => bytes.as_slice(),
            Event::Video(_, frame, _permit) => frame.data.as_ref(),
            Event::Ready(_) | Event::Secret(..) | Event::End(_) | Event::Digit(..) => {
                return Err(PyRuntimeError::new_err("missing payload"));
            }
        };
        Ok(PyBytes::new(py, data))
    }
    fn frame(&self) -> PyResult<(&str, Option<f64>, bool, u64)> {
        if let Event::Video(_, frame, _permit) = get(&self.0)? {
            return Ok((
                &frame.codec,
                frame.timestamp_ms,
                frame.keyframe,
                frame.sequence,
            ));
        }
        Err(PyRuntimeError::new_err("missing video"))
    }
    fn digit(&self) -> PyResult<(&str, f64)> {
        if let Event::Digit(_, digit, duration) = get(&self.0)? {
            return Ok((digit, *duration));
        }
        Err(PyRuntimeError::new_err("missing digit"))
    }
    fn peer(&self) -> PyResult<(&str, u16)> {
        if let Event::Invite(host, port, ..) = get(&self.0)? {
            return Ok((host, *port));
        }
        Err(PyRuntimeError::new_err("missing SIP peer"))
    }
    fn resolve(&self, password: Option<String>) -> PyResult<()> {
        if let Event::Secret(_, sender) = get(&self.0)?
            && let Ok(mut slot) = sender.lock()
            && let Some(tx) = slot.take()
        {
            drop(tx.send(password));
        }
        Ok(())
    }
    fn decide(&self, decision: Rejection) -> PyResult<()> {
        if let Event::Invite(_, _, _, sender) = get(&self.0)?
            && let Ok(mut slot) = sender.lock()
            && let Some(tx) = slot.take()
        {
            drop(tx.send(decision));
        }
        Ok(())
    }
}
