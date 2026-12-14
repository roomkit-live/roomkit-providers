//! Snapshot listeners for a notification without holding locks across calls.
use super::{Reply, lock};
use roomkit::conference::{
    ActiveSpeakerCallback, BotSessionEndedCallback, ConnectionQualityCallback, ParticipantCallback,
    TrackAudioCallback, TrackCallback, TrackVideoCallback,
};
use std::sync::{Arc, Mutex};

pub(super) struct Listeners<C>(Mutex<Arc<Vec<C>>>);
impl<C> Default for Listeners<C> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<C: Clone> Listeners<C> {
    pub(super) fn add(&self, callback: C) {
        Arc::make_mut(&mut lock(&self.0)).push(callback);
    }
    pub(super) async fn notify(&self, invoke: impl Fn(&C) -> Reply<'static>) {
        let callbacks = Arc::clone(&lock(&self.0));
        for callback in callbacks.iter() {
            if invoke(callback).await.is_err() {
                tracing::warn!("LiveKit notification callback failed");
            }
        }
    }
}
#[expect(
    clippy::struct_field_names,
    reason = "Match the backend registration methods"
)]
#[derive(Default)]
pub(super) struct Callbacks {
    pub on_participant_joined: Listeners<ParticipantCallback>,
    pub on_participant_left: Listeners<ParticipantCallback>,
    pub on_track_published: Listeners<TrackCallback>,
    pub on_track_unpublished: Listeners<TrackCallback>,
    pub on_track_muted: Listeners<TrackCallback>,
    pub on_track_unmuted: Listeners<TrackCallback>,
    pub on_track_audio: Listeners<TrackAudioCallback>,
    pub on_track_video: Listeners<TrackVideoCallback>,
    pub on_active_speaker_changed: Listeners<ActiveSpeakerCallback>,
    pub on_connection_quality: Listeners<ConnectionQualityCallback>,
    pub on_bot_session_ended: Listeners<BotSessionEndedCallback>,
}
