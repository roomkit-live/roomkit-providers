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
    pub(super) disconnect: Arc<Subscribers<TransportDisconnectCallback>>,
}
// Audio buffered before disconnect belongs to this attachment, even if the ID is reused.
pub(super) type Recipient = (Arc<VoiceSession>, Arc<AtomicBool>);
pub(super) type Capture = (Vec<Recipient>, Bytes);
pub(super) struct Playback {
    pub(super) owner: Recipient,
    pub(super) data: Bytes,
    pub(super) played: Played,
    pub(super) paused: bool,
}

pub(super) async fn capture(mut rx: mpsc::Receiver<Capture>, observers: &Observers) {
    while let Some((peers, bytes)) = rx.recv().await {
        for peer in peers {
            receive(&peer, bytes.clone(), observers).await;
        }
    }
}
pub(super) async fn receive((session, active): &Recipient, bytes: Bytes, observers: &Observers) {
    for callback in observers.audio.snapshot() {
        if active.load(Ordering::Acquire)
            && let Err(error) = callback(Arc::clone(session), bytes.clone()).await
        {
            tracing::warn!(%error,"microphone callback failed");
        }
    }
}
pub(super) async fn playback(mut rx: mpsc::Receiver<Playback>, observers: &Observers, rate: u32) {
    while let Some(Playback {
        owner: (session, active),
        data,
        played,
        paused,
    }) = rx.recv().await
    {
        if !active.load(Ordering::Acquire) {
            continue;
        }
        let frame = AudioFrame {
            data,
            sample_rate: rate,
            channels: 1,
            sample_width: 2,
            timestamp_ms: None,
            metadata: [
                ("played_bytes".into(), (played.written * 2).into()),
                ("playback_ended".into(), played.ended.into()),
                ("capture_paused".into(), paused.into()),
                ("reference_continues".into(), true.into()),
            ]
            .into_iter()
            .collect(),
        };
        for callback in observers.played.snapshot() {
            callback(Arc::clone(&session), &frame);
        }
    }
}
