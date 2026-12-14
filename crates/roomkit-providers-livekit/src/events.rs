//! Translate the RTC event stream in order, including the initial snapshot.
use super::{lock, mapping, session::Session};
use livekit::prelude::{
    RemoteParticipant, RemoteTrackPublication, RoomEvent as Event, TrackPublication,
};
use roomkit::{
    ChannelError, ConferenceParticipant,
    conference::{
        ActiveSpeakerCallback, BotSessionEndedCallback, ConnectionQualityCallback,
        ParticipantCallback, TrackAudioCallback, TrackCallback, TrackVideoCallback,
    },
    model::{ParticipantId, RoomId},
};
use std::{collections::HashSet, sync::Arc};
use tokio::sync::mpsc::UnboundedReceiver;

#[expect(
    clippy::struct_field_names,
    reason = "Match the backend registration methods"
)]
#[derive(Clone, Default)]
pub(super) struct Callbacks {
    pub on_participant_joined: Option<ParticipantCallback>,
    pub on_participant_left: Option<ParticipantCallback>,
    pub on_track_published: Option<TrackCallback>,
    pub on_track_unpublished: Option<TrackCallback>,
    pub on_track_muted: Option<TrackCallback>,
    pub on_track_unmuted: Option<TrackCallback>,
    pub on_track_audio: Option<TrackAudioCallback>,
    pub on_track_video: Option<TrackVideoCallback>,
    pub on_active_speaker_changed: Option<ActiveSpeakerCallback>,
    pub on_connection_quality: Option<ConnectionQualityCallback>,
    pub on_bot_session_ended: Option<BotSessionEndedCallback>,
}

#[derive(Default)]
struct View {
    present: HashSet<ParticipantId>,
    dominant: Option<ParticipantId>,
}

pub(super) fn start(session: &Arc<Session>, mut events: UnboundedReceiver<Event>) {
    let mut stop = session.stop.subscribe();
    let weak = Arc::downgrade(session);
    tokio::spawn(async move {
        let mut view = View::default();
        loop {
            let next = tokio::select! {biased; _=stop.changed()=>break, next=events.recv()=>next};
            let Some(session) = weak.upgrade() else { break };
            let event = match next {
                Some(Event::Moved { .. }) => {
                    drop(session.finish(Some("bot moved to another room".into())));
                    break;
                }
                Some(Event::Disconnected { reason }) => {
                    drop(session.finish(Some(format!("{reason:?}"))));
                    break;
                }
                None => {
                    drop(session.finish(Some("LiveKit event stream ended".into())));
                    break;
                }
                Some(event) => event,
            };
            tokio::select! {biased;
                _=stop.changed()=>break,
                result=view.handle(&session,event)=>if result.is_err(){
                    tracing::warn!("LiveKit conference notification failed");
                }
            }
        }
    });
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
        if changed && let Some(notify) = notify {
            notify(room.clone(), participant).await?;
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
            if added && let Some(notify) = &cb.on_track_published {
                notify(s.bot.room_id.clone(), track).await?;
            }
        }
        Ok(())
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "Ignore RTC signals outside ConferenceBackend"
    )]
    async fn handle(&mut self, s: &Session, event: Event) -> Result<(), ChannelError> {
        let cb = lock(&s.callbacks).clone();
        let room = &s.bot.room_id;
        match event {
            Event::Connected {
                participants_with_tracks,
            } => {
                for (p, tracks) in participants_with_tracks {
                    if self.arrived(s, &p, &cb).await.is_err() {
                        tracing::warn!("LiveKit initial arrival failed");
                        continue;
                    }
                    for t in tracks {
                        if self.published(s, &p, t, &cb).await.is_err() {
                            tracing::warn!("LiveKit initial publication failed");
                        }
                    }
                }
            }
            Event::ParticipantConnected(p) => self.arrived(s, &p, &cb).await?,
            Event::ParticipantDisconnected(p) => {
                let participant = mapping::remote(room, &p)?;
                lock(&s.tracks).departed(&participant.participant_id);
                self.presence(room, participant, false, &cb).await?;
            }
            Event::TrackPublished {
                publication,
                participant,
            } => self.published(s, &participant, publication, &cb).await?,
            Event::TrackUnpublished { publication, .. } => {
                let removed = lock(&s.tracks).remove(&publication.sid().to_string());
                if let (Some(track), Some(notify)) = (removed, cb.on_track_unpublished) {
                    notify(room.clone(), track).await?;
                }
            }
            Event::TrackMuted { publication, .. } => {
                Self::mute(s, &publication, true, cb.on_track_muted).await?;
            }
            Event::TrackUnmuted { publication, .. } => {
                Self::mute(s, &publication, false, cb.on_track_unmuted).await?;
            }
            Event::TrackSubscribed {
                track, publication, ..
            } => lock(&s.tracks).received(&publication, track, cb),
            Event::TrackUnsubscribed { publication, .. } => {
                lock(&s.tracks).stop(&publication.sid().to_string());
            }
            Event::TrackSubscriptionFailed { .. } => {
                tracing::warn!("LiveKit track subscription failed");
            }
            Event::ActiveSpeakersChanged { speakers } => {
                let first = speakers
                    .first()
                    .map(|p| ParticipantId::new(p.identity().to_string()))
                    .transpose()?;
                if let (Some(id), Some(notify)) =
                    (self.speaker(first), cb.on_active_speaker_changed)
                {
                    notify(room.clone(), id).await?;
                }
            }
            Event::ConnectionQualityChanged {
                quality,
                participant,
            } => {
                if let Some(notify) = cb.on_connection_quality {
                    notify(
                        room.clone(),
                        ParticipantId::new(participant.identity().to_string())?,
                        format!("{quality:?}").to_lowercase(),
                    )
                    .await?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn mute(
        s: &Session,
        t: &TrackPublication,
        muted: bool,
        cb: Option<TrackCallback>,
    ) -> Result<(), ChannelError> {
        if let TrackPublication::Remote(publication) = t {
            let changed = lock(&s.tracks).set_muted(&publication.sid().to_string(), muted);
            if let (Some(record), Some(notify)) = (changed, cb) {
                notify(s.bot.room_id.clone(), record).await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock;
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
        let callbacks = Callbacks {
            on_participant_joined: Some(record(true)),
            on_participant_left: Some(record(false)),
            ..Callbacks::default()
        };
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
