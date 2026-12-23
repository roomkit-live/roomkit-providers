//! Participant voice and video over WebRTC. The host owns signaling and authorization.
mod assembly;
mod call;
mod callbacks;
mod codec;
mod connection;
mod display;
mod events;
mod media;
mod network;
mod playback;
mod screen;
mod signaling;
mod video;

use callbacks::Subscribers;
pub use codec::VideoCodec;
pub use connection::{RTCIceCandidateInit, RTCIceServer, WebRtcConfig, WebRtcConnection};
use roomkit::{
    ChannelError,
    model::Metadata,
    video::{CallVideoBackend, VideoBackend, VideoFrame, VideoSession},
    voice::{
        AudioReceivedCallback, TransportDisconnectCallback, VoiceAudio, VoiceBackend,
        VoiceConnection, VoiceFuture, VoiceSession,
    },
};
use std::{
    collections::HashMap,
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, atomic::Ordering},
};

use video::{Source, Video};

const NAME: &str = "WebRTC";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Participant {
    session: Arc<VoiceSession>,
    connection: Arc<WebRtcConnection>,
}
#[derive(Default)]
struct Registry {
    participants: HashMap<String, Participant>,
    closed: bool,
}
struct Inner {
    registry: Mutex<Registry>,
    facet: Arc<CallVideoBackend>,
    screens: Arc<screen::Screens>,
    /// Keeps the facet's weak link to its transport alive.
    _owner: Arc<dyn VoiceBackend>,
    audio: Arc<Subscribers<AudioReceivedCallback>>,
    disconnect: Arc<Subscribers<TransportDisconnectCallback>>,
}
impl Inner {
    fn remove(&self, session: &Arc<VoiceSession>) {
        let mut registry = lock(&self.registry);
        if registry
            .participants
            .get(&session.id)
            .is_some_and(|p| Arc::ptr_eq(&p.session, session))
        {
            let participant = registry.participants.remove(&session.id);
            drop(registry);
            for video in participant.iter().flat_map(|p| &p.connection.state.videos) {
                drop(catch_unwind(AssertUnwindSafe(|| self.video_ended(video))));
            }
            for callback in self.disconnect.snapshot() {
                drop(catch_unwind(AssertUnwindSafe(|| {
                    callback(Arc::clone(session));
                })));
            }
        }
    }
    fn video_ready(&self, source: Source, session: &Arc<VideoSession>) {
        match source {
            Source::Camera => self.facet.ready(session),
            Source::Screen => self.screens.ready(session),
        }
    }
    fn video_received(&self, source: Source, session: &Arc<VideoSession>, frame: &VideoFrame) {
        match source {
            Source::Camera => self.facet.deliver(session, frame),
            Source::Screen => self.screens.deliver(session, frame),
        }
    }
    fn video_ended(&self, video: &Video) {
        match (video.source, video.session()) {
            (Source::Camera, Some(session)) => self.facet.ended(session),
            (Source::Screen, Some(session)) => self.screens.ended(session),
            (_, None) => (),
        }
    }
}
impl Drop for Inner {
    fn drop(&mut self) {
        for peer in lock(&self.registry).participants.values() {
            peer.connection.state.stop();
        }
    }
}

/// Share one transport across participants of realtime or cascaded voice channels.
/// As a [`roomkit::video::AudioVideoBackend`], it also carries the video of calls that
/// negotiated one of [`WebRtcConfig::video_codecs`].
#[derive(Clone)]
pub struct WebRtcVoiceBackend(Arc<Inner>);
impl Default for WebRtcVoiceBackend {
    fn default() -> Self {
        Self(Arc::new_cyclic(|inner| {
            let owner: Arc<dyn VoiceBackend> = Arc::new(call::Owner(Weak::clone(inner)));
            let facet = CallVideoBackend::new(Arc::downgrade(&owner))
                .with_output(Arc::new(call::Output(Weak::clone(inner), Source::Camera)));
            Inner {
                registry: Mutex::default(),
                facet: Arc::new(facet),
                screens: Arc::new(screen::Screens::new(Weak::clone(inner))),
                _owner: owner,
                audio: Arc::default(),
                disconnect: Arc::default(),
            }
        }))
    }
}
impl fmt::Debug for WebRtcVoiceBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebRtcVoiceBackend").finish_non_exhaustive()
    }
}
impl WebRtcVoiceBackend {
    /// The screen shares of calls answered with [`WebRtcConfig::screen_share`]. Pass it to a
    /// separate [`roomkit::video::VideoChannel`] and join each [`Self::screen_session`] to it.
    pub fn screens(&self) -> Arc<dyn VideoBackend> {
        Arc::<screen::Screens>::clone(&self.0.screens)
    }
    /// The screen share session of an attached call, if its offer has a section for it.
    /// It lasts as long as the call. Frames arrive while the participant shares.
    pub fn screen_session(&self, call: &VoiceSession) -> Option<Arc<VideoSession>> {
        self.0.screens.of(call)
    }
    /// Attach an answered peer to its shared RoomKit session. The video of the call
    /// becomes available to an audio/video channel, so attach before joining the room.
    ///
    /// # Errors
    /// The peer, session, or backend is closed or already attached.
    pub fn attach(
        &self,
        session: Arc<VoiceSession>,
        connection: Arc<WebRtcConnection>,
    ) -> Result<(), ChannelError> {
        let (call, peer) = (Arc::clone(&session), Arc::clone(&connection));
        self.register(session, connection)?;
        for video in &peer.state.videos {
            let track = call::session(&call, video.source, video.codec.as_str());
            let added = match video.source {
                Source::Camera => self.0.facet.add(&call, Arc::clone(&track)),
                Source::Screen => self.0.screens.add(&call, &peer, Arc::clone(&track)),
            };
            if let Err(error) = added {
                peer.state.stop();
                return Err(error);
            }
            video.attach(track);
            // A hangup during attachment may have found no video to end.
            if *peer.state.stopping.borrow() {
                self.0.video_ended(video);
            }
        }
        Ok(())
    }
    fn register(
        &self,
        session: Arc<VoiceSession>,
        connection: Arc<WebRtcConnection>,
    ) -> Result<(), ChannelError> {
        let mut registry = lock(&self.0.registry);
        let mut binding = lock(&connection.state.binding);
        if session.state() == roomkit::voice::VoiceSessionState::Ended
            || registry.closed
            || registry.participants.contains_key(&session.id)
            || binding.is_some()
            || *connection.state.stopping.borrow()
        {
            return Err("WebRTC session or peer unavailable".into());
        }
        {
            let mut meta = lock(&session.metadata);
            for key in ["transport_sample_rate", "transport_output_sample_rate"] {
                meta.insert(key.into(), playback::RATE.into());
            }
        }
        *binding = Some((Arc::clone(&session), Arc::downgrade(&self.0)));
        drop(binding);
        registry.participants.insert(
            session.id.clone(),
            Participant {
                session,
                connection,
            },
        );
        Ok(())
    }
    fn peer(&self, session: &VoiceSession) -> Option<Arc<WebRtcConnection>> {
        lock(&self.0.registry)
            .participants
            .get(&session.id)
            .filter(|p| std::ptr::eq(p.session.as_ref(), session))
            .map(|p| Arc::clone(&p.connection))
    }
}
impl VoiceBackend for WebRtcVoiceBackend {
    fn name(&self) -> &'static str {
        NAME
    }
    fn accept<'a>(&'a self, _: &'a VoiceSession, _: VoiceConnection) -> VoiceFuture<'a> {
        Box::pin(async { Err("WebRTC requires a shared session; use accept_shared".into()) })
    }
    fn accept_shared(
        &self,
        session: Arc<VoiceSession>,
        connection: VoiceConnection,
    ) -> VoiceFuture<'_> {
        Box::pin(async move {
            self.attach(
                session,
                connection
                    .downcast::<WebRtcConnection>()
                    .map_err(|_| "expected a WebRtcConnection")?,
            )
        })
    }
    fn on_audio_received(
        &self,
        callback: AudioReceivedCallback,
    ) -> Option<Box<dyn FnOnce() + Send>> {
        Some(self.0.audio.add(callback))
    }
    fn on_client_disconnected(
        &self,
        callback: TransportDisconnectCallback,
    ) -> Option<Box<dyn FnOnce() + Send>> {
        Some(self.0.disconnect.add(callback))
    }
    fn send_audio<'a>(
        &'a self,
        session: &'a VoiceSession,
        audio: VoiceAudio<'a>,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            let peer = self.peer(session).ok_or("WebRTC session is disconnected")?;
            peer.state.playback.send(audio).await
        })
    }
    fn send_message<'a>(&'a self, session: &'a VoiceSession, message: Metadata) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(peer) = self.peer(session)
                && let Some(tx) = &peer.state.notices
            {
                let text = serde_json::to_string(&message)?;
                if text.len() > 64 * 1024 {
                    return Err("WebRTC notice exceeds 64 KiB".into());
                }
                tx.try_send(text)
                    .map_err(|_| "WebRTC notice queue unavailable")?;
            }
            Ok(())
        })
    }
    fn send_transcription<'a>(
        &'a self,
        session: &'a VoiceSession,
        text: &'a str,
        role: Option<&'a str>,
    ) -> VoiceFuture<'a> {
        let message = [
            ("type".into(), "transcription".into()),
            ("text".into(), text.into()),
            ("role".into(), role.unwrap_or("user").into()),
            ("is_final".into(), true.into()),
        ]
        .into_iter()
        .collect();
        self.send_message(session, message)
    }
    fn interrupt(&self, session: &VoiceSession) {
        if let Some(p) = self.peer(session) {
            p.state.playback.interrupt(false);
        }
    }
    fn is_playing(&self, session: &VoiceSession) -> bool {
        self.peer(session)
            .is_some_and(|p| p.state.playback.playing())
    }
    fn end_of_response(&self, session: &VoiceSession) {
        if let Some(p) = self.peer(session) {
            p.state.playback.end();
        }
    }
    fn set_input_muted(&self, session: &VoiceSession, muted: bool) {
        if let Some(p) = self.peer(session) {
            p.state.muted.store(muted, Ordering::Release);
        }
    }
    fn disconnect<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(peer) = self.peer(session) {
                peer.close().await;
            }
            Ok(())
        })
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            let peers: Vec<_> = {
                let mut r = lock(&self.0.registry);
                r.closed = true;
                r.participants
                    .values()
                    .map(|p| Arc::clone(&p.connection))
                    .collect()
            };
            futures_util::future::join_all(peers.iter().map(|p| p.close())).await;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
