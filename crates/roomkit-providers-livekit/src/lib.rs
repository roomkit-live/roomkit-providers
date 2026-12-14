//! `LiveKit` transport for `RoomKit` conference channels.
mod bridge;
mod callbacks;
mod config;
mod events;
mod mapping;
mod media;
mod service;
mod session;
mod voice;

use callbacks::Callbacks;
pub use config::LiveKitConfig;
use config::Server;
use futures_util::future::BoxFuture;
use roomkit::{
    ChannelError,
    conference::{
        ActiveSpeakerCallback, BackendMintAccessOptions, BotSession, BotSessionEndedCallback,
        ConferenceAccess, ConferenceBackend, ConferenceCapability, ConferenceGrants,
        ConferenceParticipant, ConnectionQualityCallback, EnsureRoomOptions, ParticipantCallback,
        TrackAudioCallback, TrackCallback, TrackVideoCallback,
    },
    model::{ParticipantId, RoomId},
    voice::AudioChunk,
};
use session::Sessions;
use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

type Reply<'a, T = ()> = BoxFuture<'a, Result<T, ChannelError>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `LiveKit` server operations and native `WebRTC` bot sessions.
pub struct LiveKitConferenceBackend {
    server: Arc<Server>,
    sessions: Arc<Sessions>,
    callbacks: Arc<Callbacks>,
}

impl fmt::Debug for LiveKitConferenceBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveKitConferenceBackend")
            .field("config", &self.server.config)
            .finish_non_exhaustive()
    }
}

impl LiveKitConferenceBackend {
    /// Build the conference transport with host-supplied credentials.
    ///
    /// # Errors
    /// Credentials are missing, or the signalling URL or media configuration is invalid.
    pub fn new(config: LiveKitConfig) -> Result<Self, ChannelError> {
        Ok(Self {
            server: Arc::new(Server::new(config)?),
            sessions: Arc::default(),
            callbacks: Arc::default(),
        })
    }
}

macro_rules! register {
    ($($name:ident: $callback:ty),+ $(,)?) => {$(
        fn $name(&self, callback:$callback){
            self.callbacks.$name.add(callback);
        }
    )+};
}

impl ConferenceBackend for LiveKitConferenceBackend {
    fn name(&self) -> &'static str {
        "livekit"
    }
    fn address_keys(&self) -> &[String] {
        static KEYS: std::sync::LazyLock<[String; 1]> =
            std::sync::LazyLock::new(|| ["sip.phoneNumber".into()]);
        KEYS.as_slice()
    }
    fn capabilities(&self) -> ConferenceCapability {
        mapping::capabilities(&self.server.config)
    }
    fn ensure_room<'a>(&'a self, room: &'a RoomId, options: EnsureRoomOptions) -> Reply<'a> {
        Box::pin(self.server.ensure(room, options))
    }
    fn close_room<'a>(&'a self, room: &'a RoomId) -> Reply<'a> {
        Box::pin(self.server.delete(room))
    }
    fn mint_access<'a>(
        &'a self,
        room: &'a RoomId,
        id: &'a ParticipantId,
        grants: ConferenceGrants,
        options: BackendMintAccessOptions,
    ) -> Reply<'a, ConferenceAccess> {
        Box::pin(async move { self.server.access(room, id.as_str(), grants, options, true) })
    }
    fn list_participants<'a>(&'a self, room: &'a RoomId) -> Reply<'a, Vec<ConferenceParticipant>> {
        Box::pin(self.server.list(room))
    }
    fn join_as_bot<'a>(
        &'a self,
        room: &'a RoomId,
        identity: &'a str,
        grants: ConferenceGrants,
    ) -> Reply<'a, BotSession> {
        Box::pin(self.sessions.join(
            &self.server,
            room,
            identity,
            grants,
            Arc::clone(&self.callbacks),
        ))
    }
    fn leave<'a>(&'a self, bot: &'a BotSession) -> Reply<'a> {
        Box::pin(self.sessions.leave(bot))
    }
    fn subscribe_track<'a>(&'a self, bot: &'a BotSession, track: &'a str) -> Reply<'a> {
        Box::pin(async move {
            self.sessions.get(bot)?.subscribe(track, true);
            Ok(())
        })
    }
    fn unsubscribe_track<'a>(&'a self, bot: &'a BotSession, track: &'a str) -> Reply<'a> {
        Box::pin(async move {
            self.sessions.get(bot)?.subscribe(track, false);
            Ok(())
        })
    }
    fn remove_participant<'a>(&'a self, room: &'a RoomId, id: &'a ParticipantId) -> Reply<'a> {
        Box::pin(self.server.remove(room, id.to_string()))
    }
    fn mute_track<'a>(&'a self, room: &'a RoomId, track: &'a str) -> Reply<'a> {
        Box::pin(self.server.mute(room, track, true))
    }
    fn unmute_track<'a>(&'a self, room: &'a RoomId, track: &'a str) -> Reply<'a> {
        Box::pin(self.server.mute(room, track, false))
    }
    fn update_bot_grants<'a>(&'a self, bot: &'a BotSession, grants: ConferenceGrants) -> Reply<'a> {
        Box::pin(async move {
            let live = self.sessions.get(bot)?;
            // LiveKit's ParticipantPermission cannot change a room_admin claim.
            // Let the channel rejoin with a new token instead.
            if live.moderate != grants.moderate {
                return Err("Changing LiveKit moderator rights requires a fresh bot token".into());
            }
            self.server
                .update(&live.bot.room_id, &live.bot.identity, grants)
                .await
        })
    }
    fn publish_audio<'a>(&'a self, bot: &'a BotSession, chunk: AudioChunk) -> Reply<'a> {
        Box::pin(async move { self.sessions.get(bot)?.publish(chunk).await })
    }
    fn stop_playback<'a>(&'a self, bot: &'a BotSession) -> Reply<'a> {
        Box::pin(async move {
            if let Ok(session) = self.sessions.get(bot) {
                session.voice.stop();
            }
            Ok(())
        })
    }
    fn close(&self) -> Reply<'_> {
        Box::pin(async move {
            let result = self.sessions.close().await;
            self.server.client.lock().await.take();
            result
        })
    }

    register! {
        on_participant_joined:ParticipantCallback,
        on_participant_left:ParticipantCallback,
        on_track_published:TrackCallback,
        on_track_unpublished:TrackCallback,
        on_track_muted:TrackCallback,
        on_track_unmuted:TrackCallback,
        on_track_audio:TrackAudioCallback,
        on_track_video:TrackVideoCallback,
        on_active_speaker_changed:ActiveSpeakerCallback,
        on_connection_quality:ConnectionQualityCallback,
        on_bot_session_ended:BotSessionEndedCallback,
    }
}

#[cfg(test)]
mod tests;
