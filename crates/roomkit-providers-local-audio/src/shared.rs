//! Attach a session to an external microphone and replay before provider connect.
use super::{
    delivery::{Capture, Listener, Recipient},
    lock,
    media::Media,
};
use bytes::Bytes;
use roomkit::{
    ChannelError,
    voice::{
        AudioCaptureSource, AudioFrame, CaptureMark, CaptureSubscribeOptions, CaptureSubscription,
        VoiceSession,
    },
};
use std::sync::{Arc, Mutex, Weak};

/// Blocks captured during a replay that wait for its end.
const WAITING: usize = 64;

pub(super) struct Subscription(CaptureSubscription);
impl Drop for Subscription {
    fn drop(&mut self) {
        self.0.unsubscribe();
    }
}
pub(super) struct Replay {
    backlog: Vec<(Recipient, Bytes)>,
    input: Arc<Input>,
    recipient: Recipient,
    media: Arc<Media>,
}
struct Pending<'a> {
    backend: &'a super::LocalAudioBackend,
    recipient: &'a Recipient,
    committed: bool,
}
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.backend
                .detach(&self.recipient.0, Some(&self.recipient.1));
        }
    }
}
impl Replay {
    pub(super) async fn finish(
        self,
        backend: &super::LocalAudioBackend,
    ) -> Result<(), ChannelError> {
        let mut pending = Pending {
            backend,
            recipient: &self.recipient,
            committed: false,
        };
        for (peer, bytes) in self.backlog {
            self.media.replay(&peer, bytes).await;
        }
        if !self.recipient.1.load(std::sync::atomic::Ordering::Acquire) {
            return Err("capture session detached during replay".into());
        }
        self.input.go_live(&self.media);
        pending.committed = true;
        Ok(())
    }
}
type Block = (Listener, Bytes, Option<std::time::Duration>);
/// Where captured audio goes: the source's backlog first, then what is said while it is
/// replayed, then the queue the speaker's reference takes, in the order of the devices.
enum Handoff {
    Backlog(Vec<(Recipient, Bytes)>),
    Waiting(Vec<Block>),
    Live,
}
struct Input {
    media: Weak<Media>,
    recipient: Recipient,
    handoff: Mutex<Handoff>,
}
impl Input {
    fn capture(&self, frame: &AudioFrame) {
        let Some(media) = self.media.upgrade() else {
            return;
        };
        let Some(listener) = media.subscribed_listener(&self.recipient) else {
            return;
        };
        let data = mono(frame);
        let age = frame
            .metadata
            .get("capture_latency_us")
            .and_then(serde_json::Value::as_u64)
            .map(std::time::Duration::from_micros);
        match &mut *lock(&self.handoff) {
            Handoff::Backlog(batch) if listener.heard => batch.push((listener.peer, data)),
            Handoff::Backlog(_) => {}
            Handoff::Waiting(blocks) if blocks.len() < WAITING => {
                blocks.push((listener, data, age));
            }
            Handoff::Waiting(_) => media.lose(&Capture::Microphone(vec![listener], data, age)),
            Handoff::Live => media.enqueue(vec![listener], data, age),
        }
    }
    fn go_live(&self, media: &Media) {
        let mut handoff = lock(&self.handoff);
        if let Handoff::Waiting(blocks) = std::mem::replace(&mut *handoff, Handoff::Live) {
            for (listener, data, age) in blocks {
                media.enqueue(vec![listener], data, age);
            }
        }
    }
}
fn mono(frame: &AudioFrame) -> Bytes {
    if frame.channels == 1 {
        return frame.data.clone();
    }
    frame
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[a, b, c, d]| {
            i16::midpoint(i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])).to_le_bytes()
        })
        .collect()
}
fn mark(session: &VoiceSession) -> Option<CaptureMark> {
    let metadata = lock(&session.metadata);
    let value = metadata.get("capture_since").filter(|v| !v.is_null())?;
    serde_json::from_value(value.clone())
        .inspect_err(|_| tracing::warn!("invalid capture_since; starting with live audio"))
        .ok()
}
pub(super) fn attach(
    media: &Arc<Media>,
    recipient: Recipient,
    source: &dyn AudioCaptureSource,
) -> Result<Replay, ChannelError> {
    let session = &recipient.0;
    let input = Arc::new(Input {
        media: Arc::downgrade(media),
        recipient: recipient.clone(),
        handoff: Mutex::new(Handoff::Backlog(Vec::new())),
    });
    let callback = Arc::clone(&input);
    let sub = source.subscribe(
        Arc::new(move |frame| callback.capture(frame)),
        CaptureSubscribeOptions {
            since: mark(session),
            name: Some(format!("session:{}", session.id)),
        },
    )?;
    let backlog = match std::mem::replace(&mut *lock(&input.handoff), Handoff::Waiting(Vec::new()))
    {
        Handoff::Backlog(batch) => batch,
        Handoff::Waiting(_) | Handoff::Live => Vec::new(),
    };
    media.retain_source(session, Subscription(sub))?;
    Ok(Replay {
        backlog,
        input,
        recipient,
        media: Arc::clone(media),
    })
}
