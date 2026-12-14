//! Translate the RTC event stream in order, including the initial snapshot.
use super::{
    callbacks::{Callbacks, Listeners},
    lock, mapping,
    session::Session,
};
use livekit::prelude::{
    RemoteParticipant, RemoteTrackPublication, RoomEvent as Event, TrackPublication,
};
use roomkit::{
    ChannelError, ConferenceParticipant,
    conference::TrackCallback,
    model::{ParticipantId, RoomId},
};
use std::{collections::HashSet, sync::Arc};
use tokio::sync::mpsc::{self, UnboundedReceiver};

#[derive(Default)]
struct View {
    present: HashSet<ParticipantId>,
    dominant: Option<ParticipantId>,
}

// The SDK's receiver is unbounded. Keep draining it while an application
// callback waits, so disconnect and room changes can always stop delivery.
const MAX_EVENTS: usize = 512;

pub(super) fn start(session: &Arc<Session>, mut events: UnboundedReceiver<Event>) {
    let (send, mut pending) = mpsc::channel(MAX_EVENTS);
    let mut stop = session.stop.subscribe();
    let weak = Arc::downgrade(session);
    tokio::spawn(async move {
        loop {
            let next = tokio::select! {biased; _=stop.changed()=>break, next=events.recv()=>next};
            let Some(session) = weak.upgrade() else { break };
            if let Err(reason) = forward(&session, next, &send) {
                drop(session.finish(Some(reason)));
                break;
            }
        }
    });
    let mut stop = session.stop.subscribe();
    let weak = Arc::downgrade(session);
    tokio::spawn(async move {
        let mut view = View::default();
        loop {
            let event = tokio::select! {biased; _=stop.changed()=>break, next=pending.recv()=>next};
            let (Some(session), Some(event)) = (weak.upgrade(), event) else {
                break;
            };
            tokio::select! {biased;
                _=stop.changed()=>break,
                result=view.handle(&session,event)=>if result.is_err(){tracing::warn!("LiveKit conference notification failed");}
            }
        }
    });
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "Only queue conference notifications"
)]
fn forward(s: &Session, next: Option<Event>, send: &mpsc::Sender<Event>) -> Result<(), String> {
    let Some(event) = next else {
        return Err("LiveKit event stream ended".into());
    };
    match event {
        Event::Disconnected { reason } => Err(format!("{reason:?}")),
        // LiveKit dispatches the new credential before the destination roster.
        // Waiting for Moved would report those tracks in the original room.
        Event::TokenRefreshed { token } if !s.server.matches_room(&s.bot, &token) => {
            Err("bot credentials changed room or identity".into())
        }
        Event::Moved { .. } => Err("bot moved to another room".into()),
        Event::Connected { .. }
        | Event::ParticipantConnected(_)
        | Event::ParticipantDisconnected(_)
        | Event::TrackPublished { .. }
        | Event::TrackUnpublished { .. }
        | Event::TrackMuted { .. }
        | Event::TrackUnmuted { .. }
        | Event::TrackSubscribed { .. }
        | Event::TrackUnsubscribed { .. }
        | Event::TrackSubscriptionFailed { .. }
        | Event::ActiveSpeakersChanged { .. }
        | Event::ConnectionQualityChanged { .. } => queue(send, event),
        _ => Ok(()),
    }
}

fn queue(send: &mpsc::Sender<Event>, event: Event) -> Result<(), String> {
    match send.try_send(event) {
        Ok(())
        | Err(mpsc::error::TrySendError::Full(
            Event::ActiveSpeakersChanged { .. } | Event::ConnectionQualityChanged { .. },
        )) => Ok(()),
        Err(_) => Err("LiveKit conference event queue unavailable".into()),
    }
}

impl View {
    fn speaker(&mut self, id: Option<ParticipantId>) -> Option<ParticipantId> {
        if self.dominant == id {
            return None;
        }
        self.dominant.clone_from(&id);
        id
    }

    async fn arrived(
        &mut self,
        s: &Session,
        p: &RemoteParticipant,
        cb: &Callbacks,
    ) -> Result<(), ChannelError> {
        let participant = mapping::remote(&s.bot.room_id, p)?;
        self.presence(&s.bot.room_id, participant, true, cb).await
    }

    async fn presence(
        &mut self,
        room: &RoomId,
        participant: ConferenceParticipant,
        joined: bool,
        cb: &Callbacks,
    ) -> Result<(), ChannelError> {
        let id = &participant.participant_id;
        let (changed, notify) = if joined {
            (self.present.insert(id.clone()), &cb.on_participant_joined)
        } else {
            if self.dominant.as_ref() == Some(id) {
                self.dominant = None;
            }
            (self.present.remove(id), &cb.on_participant_left)
        };
        if changed {
            notify
                .notify(|f| f(room.clone(), participant.clone()))
                .await;
        }
        Ok(())
    }

    async fn published(
        &mut self,
        s: &Session,
        p: &RemoteParticipant,
        t: RemoteTrackPublication,
        cb: &Callbacks,
    ) -> Result<(), ChannelError> {
        self.arrived(s, p, cb).await?;
        if let Some(track) = mapping::publication(&s.bot.room_id, p, &t) {
            let added = lock(&s.tracks).insert(track.clone(), t);
            if added {
                cb.on_track_published
                    .notify(|f| f(s.bot.room_id.clone(), track.clone()))
                    .await;
            }
        }
        Ok(())
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "Ignore RTC signals outside ConferenceBackend"
    )]
    async fn handle(&mut self, s: &Session, event: Event) -> Result<(), ChannelError> {
        let cb = &s.callbacks;
        let room = &s.bot.room_id;
        match event {
            Event::Connected {
                participants_with_tracks,
            } => {
                for (p, tracks) in participants_with_tracks {
                    if self.arrived(s, &p, cb).await.is_err() {
                        tracing::warn!("LiveKit initial arrival failed");
                        continue;
                    }
                    for t in tracks {
                        if self.published(s, &p, t, cb).await.is_err() {
                            tracing::warn!("LiveKit initial publication failed");
                        }
                    }
                }
            }
            Event::ParticipantConnected(p) => self.arrived(s, &p, cb).await?,
            Event::ParticipantDisconnected(p) => {
                let participant = mapping::remote(room, &p)?;
                lock(&s.tracks).departed(&participant.participant_id);
                self.presence(room, participant, false, cb).await?;
            }
            Event::TrackPublished {
                publication,
                participant,
            } => self.published(s, &participant, publication, cb).await?,
            Event::TrackUnpublished { publication, .. } => {
                let removed = lock(&s.tracks).remove(&publication.sid().to_string());
                if let Some(track) = removed {
                    cb.on_track_unpublished
                        .notify(|f| f(room.clone(), track.clone()))
                        .await;
                }
            }
            Event::TrackMuted { publication, .. } => {
                Self::mute(s, &publication, true, &cb.on_track_muted).await;
            }
            Event::TrackUnmuted { publication, .. } => {
                Self::mute(s, &publication, false, &cb.on_track_unmuted).await;
            }
            Event::TrackSubscribed {
                track, publication, ..
            } => lock(&s.tracks).received(&publication, track, Arc::clone(cb)),
            Event::TrackUnsubscribed { publication, .. } => {
                lock(&s.tracks).stop(&publication.sid().to_string());
            }
            Event::TrackSubscriptionFailed { .. } => {
                tracing::warn!("LiveKit track subscription failed");
            }
            Event::ActiveSpeakersChanged { speakers } => {
                let loudest = dominant(speakers.iter().map(|p| (p.identity(), p.audio_level())))
                    .map(|id| ParticipantId::new(id.to_string()))
                    .transpose()?;
                if let Some(id) = self.speaker(loudest) {
                    cb.on_active_speaker_changed
                        .notify(|f| f(room.clone(), id.clone()))
                        .await;
                }
            }
            Event::ConnectionQualityChanged {
                quality,
                participant,
            } => {
                let id = ParticipantId::new(participant.identity().to_string())?;
                let level = format!("{quality:?}").to_lowercase();
                cb.on_connection_quality
                    .notify(|f| f(room.clone(), id.clone(), level.clone()))
                    .await;
            }
            _ => {}
        }
        Ok(())
    }

    async fn mute(s: &Session, t: &TrackPublication, muted: bool, cb: &Listeners<TrackCallback>) {
        if let TrackPublication::Remote(publication) = t {
            let changed = lock(&s.tracks).set_muted(&publication.sid().to_string(), muted);
            if let Some(record) = changed {
                cb.notify(|f| f(s.bot.room_id.clone(), record.clone()))
                    .await;
            }
        }
    }
}

fn dominant<T>(speakers: impl IntoIterator<Item = (T, f32)>) -> Option<T> {
    speakers
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(speaker, _)| speaker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock;
    use roomkit::conference::ParticipantCallback;
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn initial_roster_and_live_events_share_one_presence_history() -> Result<(), ChannelError>
    {
        let mut view = View::default();
        let room = RoomId::new("meeting")?;
        let id = ParticipantId::new("listener")?;
        let guest = ConferenceParticipant::new(id.clone());
        let seen: Arc<Mutex<Vec<_>>> = Arc::default();
        let record = |joined| -> ParticipantCallback {
            let seen = Arc::clone(&seen);
            Arc::new(move |room, guest| {
                lock(&seen).push((room, guest.participant_id, joined));
                Box::pin(async { Ok(()) })
            })
        };
        let callbacks = Callbacks::default();
        callbacks.on_participant_joined.add(record(true));
        callbacks.on_participant_left.add(record(false));
        for present in [true, true, false, false, true] {
            view.presence(&room, guest.clone(), present, &callbacks)
                .await?;
        }
        assert_eq!(
            *lock(&seen),
            [true, false, true].map(|joined| (room.clone(), id.clone(), joined))
        );
        Ok(())
    }

    #[test]
    fn silence_resets_dominant_speaker() -> Result<(), ChannelError> {
        let mut view = View::default();
        let a = Some(ParticipantId::new("a")?);
        let b = Some(ParticipantId::new("b")?);
        assert_eq!(view.speaker(a.clone()), a);
        assert_eq!(view.speaker(a), None);
        assert_eq!(view.speaker(b.clone()), b);
        assert_eq!(view.speaker(None), None);
        assert_eq!(view.speaker(b.clone()), b);
        Ok(())
    }
}

#[cfg(test)]
mod ordering {
    use super::*;

    #[test]
    fn dominant_speaker_does_not_depend_on_sdk_sort_order() {
        assert_eq!(dominant([("quiet", 0.2), ("loud", 0.9)]), Some("loud"));
        assert_eq!(dominant([("loud", 0.9), ("quiet", 0.2)]), Some("loud"));
    }

    #[test]
    fn full_queue_can_skip_a_level_report_but_must_fail_on_a_lost_arrival() {
        let (tx, _rx) = mpsc::channel(1);
        let snapshot = || Event::Connected {
            participants_with_tracks: Vec::new(),
        };
        assert!(queue(&tx, snapshot()).is_ok());
        assert!(
            queue(
                &tx,
                Event::ActiveSpeakersChanged {
                    speakers: Vec::new()
                }
            )
            .is_ok()
        );
        assert!(queue(&tx, snapshot()).is_err());
    }
}
