//! Attach a session to an external microphone and replay before provider connect.
use super::{delivery::Recipient, lock, media::Media};
use bytes::Bytes;
use roomkit::{
    ChannelError,
    voice::{
        AudioCaptureSource, AudioFrame, CaptureMark, CaptureSubscribeOptions, CaptureSubscription,
        VoiceSession,
    },
};
use std::sync::{Arc, Mutex, Weak};

pub(super) struct Subscription {
    handle: CaptureSubscription,
    worker: Option<tokio::task::JoinHandle<()>>,
}
impl Drop for Subscription {
    fn drop(&mut self) {
        self.handle.unsubscribe();
        if let Some(worker) = self.worker.take() {
            worker.abort();
        }
    }
}
pub(super) struct Replay {
    backlog: Vec<(Recipient, Bytes)>,
    ready: tokio::sync::oneshot::Sender<()>,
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
        self.ready
            .send(())
            .map_err(|()| "capture session detached during replay")?;
        pending.committed = true;
        Ok(())
    }
}
struct Input {
    media: Weak<Media>,
    recipient: Recipient,
    // Only accept's replay uses this queue. After that, capture uses the device's bounded handoff.
    pending: Mutex<Option<Vec<(Recipient, Bytes)>>>,
    live: tokio::sync::mpsc::Sender<(Recipient, Bytes, Option<std::time::Duration>)>,
}
impl Input {
    fn capture(&self, frame: &AudioFrame) {
        let Some(media) = self.media.upgrade() else {
            return;
        };
        let Some(peer) = media.subscribed_recipient(&self.recipient) else {
            return;
        };
        let data = mono(frame);
        let mut pending = lock(&self.pending);
        if let Some(batch) = pending.as_mut() {
            batch.push((peer, data));
        } else {
            drop(pending);
            let age = frame
                .metadata
                .get("capture_latency_us")
                .and_then(serde_json::Value::as_u64)
                .map(std::time::Duration::from_micros);
            if self.live.try_send((peer, data, age)).is_err() {
                media.note_dropped_input();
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
    let (live, mut receiver) = tokio::sync::mpsc::channel(64);
    let input = Arc::new(Input {
        live,
        media: Arc::downgrade(media),
        recipient: recipient.clone(),
        pending: Mutex::new(Some(Vec::new())),
    });
    let callback = Arc::clone(&input);
    let sub = source.subscribe(
        Arc::new(move |frame| callback.capture(frame)),
        CaptureSubscribeOptions {
            since: mark(session),
            name: Some(format!("session:{}", session.id)),
        },
    )?;
    let mut subscription = Subscription {
        handle: sub,
        worker: None,
    };
    let backlog = lock(&input.pending).take().unwrap_or_default();
    let (ready, gate) = tokio::sync::oneshot::channel();
    let output = Arc::downgrade(media);
    subscription.worker = Some(tokio::spawn(async move {
        if gate.await.is_err() {
            return;
        }
        while let Some((peer, bytes, age)) = receiver.recv().await {
            let Some(media) = output.upgrade() else {
                break;
            };
            media.enqueue(vec![peer], bytes, age);
        }
    }));
    media.retain_source(session, subscription)?;
    Ok(Replay {
        backlog,
        ready,
        recipient,
        media: Arc::clone(media),
    })
}
