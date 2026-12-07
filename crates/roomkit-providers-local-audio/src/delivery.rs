//! Bounded handoff from device threads to application callbacks.
use super::{AudioPlayedCallback, callbacks::Subscribers, speaker::Played};
use bytes::Bytes;
use roomkit::voice::{
    AudioFrame, AudioReceivedCallback, TransportDisconnectCallback, VoiceSession,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::mpsc;

#[derive(Default)]
pub(super) struct Observers {
    pub(super) audio: Arc<Subscribers<AudioReceivedCallback>>,
    pub(super) played: Arc<Subscribers<AudioPlayedCallback>>,
    pub(super) physical: Arc<Subscribers<AudioPlayedCallback>>,
    pub(super) disconnect: Arc<Subscribers<TransportDisconnectCallback>>,
}
// Audio buffered before disconnect belongs to this attachment, even if the ID is reused.
#[derive(Clone)]
pub(super) struct Recipient(
    pub(super) Arc<VoiceSession>,
    pub(super) Arc<AtomicBool>,
    pub(super) Option<Arc<super::echo::EchoStream>>,
);
pub(super) enum Capture {
    Microphone(Vec<Recipient>, Bytes, Option<std::time::Duration>),
    Reference(
        Vec<Arc<super::echo::EchoStream>>,
        Bytes,
        Option<std::time::Duration>,
    ),
}
pub(super) struct Playback {
    pub(super) owner: Recipient,
    pub(super) listeners: Vec<(Recipient, bool, u64)>,
    pub(super) data: Bytes,
    pub(super) played: Played,
    pub(super) rendered_samples: u64,
    pub(super) paused: bool,
}

pub(super) async fn capture(
    mut rx: mpsc::Receiver<Capture>,
    observers: &Observers,
    media: std::sync::Weak<super::Media>,
) {
    // A slow upstream audio observer can drop microphone packets without ever
    // stalling reference processing or reporting a physical device failure.
    let (tx, mut processed) = mpsc::channel::<(Recipient, Bytes)>(64);
    let process = async move {
        while let Some(event) = rx.recv().await {
            match event {
                Capture::Microphone(peers, bytes, age) => {
                    for peer in peers {
                        if let Some(pcm) = peer.process(bytes.clone(), age)
                            && tx.try_send((peer, pcm)).is_err()
                            && let Some(media) = media.upgrade()
                        {
                            media.note_dropped_input();
                        }
                    }
                }
                Capture::Reference(streams, bytes, delay) => {
                    for stream in streams {
                        stream.reference(bytes.clone(), delay);
                    }
                }
            }
        }
    };
    let notify = async {
        while let Some((peer, pcm)) = processed.recv().await {
            peer.notify(pcm, observers).await;
        }
    };
    tokio::join!(process, notify);
}
impl Recipient {
    fn process(&self, bytes: Bytes, age: Option<std::time::Duration>) -> Option<Bytes> {
        if !self.1.load(Ordering::Acquire) {
            return None;
        }
        Some(match &self.2 {
            Some(echo) => echo.process(bytes, age),
            None => bytes,
        })
    }
    async fn notify(&self, bytes: Bytes, observers: &Observers) {
        for callback in observers.audio.snapshot() {
            if self.1.load(Ordering::Acquire)
                && let Err(error) = callback(Arc::clone(&self.0), bytes.clone()).await
            {
                tracing::warn!(%error,"microphone callback failed");
            }
        }
    }
    pub(super) async fn replay(&self, bytes: Bytes, observers: &Observers) {
        if let Some(bytes) = self.process(bytes, None) {
            self.notify(bytes, observers).await;
        }
    }
}
pub(super) async fn playback(mut rx: mpsc::Receiver<Playback>, observers: &Observers, rate: u32) {
    while let Some(Playback {
        owner: Recipient(session, active, _),
        listeners,
        data,
        played,
        rendered_samples,
        paused,
    }) = rx.recv().await
    {
        let mut frame = AudioFrame {
            data,
            sample_rate: rate,
            channels: 1,
            sample_width: 2,
            timestamp_ms: None,
            metadata: [
                ("played_bytes".into(), (played.written * 2).into()),
                ("rendered_samples".into(), rendered_samples.into()),
                ("playback_ended".into(), played.ended.into()),
                ("capture_paused".into(), paused.into()),
                ("reference_continues".into(), true.into()),
            ]
            .into_iter()
            .collect(),
        };
        if active.load(Ordering::Acquire) {
            for callback in observers.played.snapshot() {
                callback(Arc::clone(&session), &frame);
            }
        }
        let physical = observers.physical.snapshot();
        if physical.is_empty() {
            continue;
        }
        // A channel may run its echo filter from this callback. Preserve block
        // order without blocking the async executor or the device thread.
        let worker = tokio::task::spawn_blocking(move || {
            if active.load(Ordering::Acquire) {
                for callback in &physical {
                    callback(Arc::clone(&session), &frame);
                }
            }
            // Each open microphone hears the shared speaker. Only the owner
            // advances its playback position or finishes a response.
            frame.metadata.insert("played_bytes".into(), 0.into());
            frame.metadata.insert("playback_ended".into(), false.into());
            for (Recipient(listener, attached, _), paused, position) in listeners {
                if attached.load(Ordering::Acquire) {
                    frame
                        .metadata
                        .insert("capture_paused".into(), paused.into());
                    frame
                        .metadata
                        .insert("rendered_samples".into(), position.into());
                    for callback in &physical {
                        callback(Arc::clone(&listener), &frame);
                    }
                }
            }
        });
        if let Err(error) = worker.await {
            tracing::warn!(%error, "physical playback observer failed");
        }
    }
}
