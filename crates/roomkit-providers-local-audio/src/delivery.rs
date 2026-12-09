//! Bounded handoff from device threads to application callbacks.
use super::echo_taps::{Callback, Captured};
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
    pub(super) aec_taps: Arc<Subscribers<Callback>>,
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
/// Who a captured block is for. A canceller hears the blocks its session does not.
pub(super) struct Listener {
    pub(super) peer: Recipient,
    pub(super) heard: bool,
    missing: i64,
}
impl Listener {
    /// `None` when nothing reads this block.
    pub(super) fn new(peer: Recipient, heard: bool) -> Option<Self> {
        let missing = peer.2.as_ref().map(|echo| echo.missing());
        (heard || missing.is_some()).then(|| Self {
            peer,
            heard,
            missing: missing.unwrap_or_default(),
        })
    }
    pub(super) fn lose(&self, pcm: &[u8]) {
        if let Some(echo) = &self.peer.2 {
            echo.lose_capture(pcm);
        }
    }
}
pub(super) enum Capture {
    Microphone(Vec<Listener>, Bytes, Option<std::time::Duration>),
    Reference(
        Vec<(Arc<super::echo::EchoStream>, i64)>,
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
    let (tx, mut processed) = mpsc::channel::<(Recipient, Captured)>(64);
    let process = async move {
        while let Some(event) = rx.recv().await {
            match event {
                Capture::Microphone(listeners, bytes, age) => {
                    for Listener {
                        peer,
                        heard,
                        missing,
                    } in listeners
                    {
                        if let Some(pcm) = peer.process(
                            bytes.clone(),
                            age,
                            missing,
                            !observers.aec_taps.is_empty(),
                            heard,
                        ) && heard
                            && tx.try_send((peer, pcm)).is_err()
                            && let Some(media) = media.upgrade()
                        {
                            media.note_dropped_input();
                        }
                    }
                }
                Capture::Reference(streams, bytes, delay) => {
                    for (stream, missing) in streams {
                        stream.reference(
                            bytes.clone(),
                            delay,
                            missing,
                            !observers.aec_taps.is_empty(),
                        );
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
    fn process(
        &self,
        bytes: Bytes,
        age: Option<std::time::Duration>,
        missing: i64,
        tapping: bool,
        heard: bool,
    ) -> Option<Captured> {
        if !self.1.load(Ordering::Acquire) {
            return None;
        }
        Some(match &self.2 {
            Some(echo) => echo.process(bytes, age, missing, tapping, heard),
            None => bytes.into(),
        })
    }
    async fn notify(&self, capture: Captured, observers: &Observers) {
        if let Some((raw, reference)) = capture.taps {
            let callbacks = observers.aec_taps.snapshot();
            let peer = self.clone();
            let notify = tokio::task::spawn_blocking(move || {
                for callback in callbacks {
                    if peer.1.load(Ordering::Acquire) {
                        callback(Arc::clone(&peer.0), "transport_raw", &raw);
                        callback(Arc::clone(&peer.0), "aec_reference", &reference);
                    }
                }
            });
            if let Err(error) = notify.await {
                tracing::warn!(%error, "native AEC observer failed");
            }
        }
        let bytes = capture.pcm;
        for callback in observers.audio.snapshot() {
            if self.1.load(Ordering::Acquire)
                && let Err(error) = callback(Arc::clone(&self.0), bytes.clone()).await
            {
                tracing::warn!(%error,"microphone callback failed");
            }
        }
    }
    pub(super) async fn replay(&self, bytes: Bytes, observers: &Observers) {
        let missing = self.2.as_ref().map_or(0, |echo| echo.missing());
        if let Some(bytes) =
            self.process(bytes, None, missing, !observers.aec_taps.is_empty(), true)
        {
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
