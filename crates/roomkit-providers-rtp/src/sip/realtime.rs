//! Attach a realtime channel to an established SIP leg without owning that leg.
mod playout;
mod routes;

use super::{Ready, SipVoiceBackend, Subscribers, Unsubscribe, lock};
use roomkit::{
    model::Metadata,
    voice::{
        AudioPlayedCallback, AudioReceivedCallback, VoiceAudio, VoiceBackend, VoiceConnection,
        VoiceFuture, VoiceSession, VoiceSessionState,
    },
};
use routes::Routes;
use std::{
    fmt,
    sync::{Arc, Weak},
};

/// Realtime PCM transport for a shared SIP listener.
///
/// Pass the original SIP session to the realtime channel's `start_session`.
/// The channel converts between its model rates and the negotiated PCM rate.
/// Closing the adapter leaves the listener and its calls under application control.
pub struct SipRealtimeTransport {
    backend: Arc<SipVoiceBackend>,
    routes: Arc<Routes>,
}

impl fmt::Debug for SipRealtimeTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SipRealtimeTransport")
            .field("sessions", &self.routes.len())
            .finish_non_exhaustive()
    }
}

impl SipRealtimeTransport {
    /// Subscribe to a SIP backend without taking ownership of its lifecycle.
    pub fn new(backend: Arc<SipVoiceBackend>) -> Self {
        let routes = Arc::new(Routes::default());
        routes.listen(&backend);
        Self { backend, routes }
    }

    /// Bind the realtime session to an established call on this backend.
    ///
    /// # Errors
    /// Rejects unknown, ended or already bound sessions and a closed adapter.
    pub fn accept(
        &self,
        session: Arc<VoiceSession>,
        connection: Arc<VoiceSession>,
    ) -> VoiceFuture<'_> {
        Box::pin(async move { self.routes.bind(&self.backend, session, connection) })
    }
}

impl VoiceBackend for SipRealtimeTransport {
    fn name(&self) -> &'static str {
        "SIPRealtimeTransport"
    }

    fn accept<'a>(&'a self, _: &'a VoiceSession, _: VoiceConnection) -> VoiceFuture<'a> {
        Box::pin(async { Err("SIP callbacks require a shared session; use accept_shared".into()) })
    }

    fn accept_shared(
        &self,
        session: Arc<VoiceSession>,
        connection: VoiceConnection,
    ) -> VoiceFuture<'_> {
        Box::pin(async move {
            let leg = connection
                .downcast::<VoiceSession>()
                .map_err(|_| "expected a SIP VoiceSession")?;
            self.routes.bind(&self.backend, session, leg)
        })
    }

    fn on_audio_received(&self, callback: AudioReceivedCallback) -> Option<Unsubscribe> {
        Some(self.routes.audio.add(callback))
    }

    fn on_client_disconnected(&self, callback: Ready) -> Option<Unsubscribe> {
        Some(self.routes.disconnected.add(callback))
    }

    fn set_trace_emitter(&self, emitter: Option<Arc<dyn Fn(Metadata) + Send + Sync>>) {
        self.backend.set_trace_emitter(emitter);
    }

    fn supports_playback_callback(&self) -> bool {
        true
    }

    fn on_audio_played(&self, callback: AudioPlayedCallback) -> Option<Unsubscribe> {
        Some(self.routes.played.add(callback))
    }

    fn send_audio<'a>(
        &'a self,
        session: &'a VoiceSession,
        audio: VoiceAudio<'a>,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let VoiceAudio::Bytes(data) = audio
                && let Some(link) = self.routes.link(session)
                && link.leg.state() != VoiceSessionState::Ended
            {
                link.output.push(data).await?;
            }
            Ok(())
        })
    }

    fn is_playing(&self, session: &VoiceSession) -> bool {
        self.routes
            .link(session)
            .is_some_and(|link| link.output.active())
    }

    fn wait_playback<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a, bool> {
        Box::pin(async move {
            let Some(link) = self.routes.link(session) else {
                return Ok(true);
            };
            Ok(link.output.wait().await)
        })
    }

    fn end_of_response(&self, session: &VoiceSession) {
        if let Some(link) = self.routes.link(session) {
            link.output.end();
        }
    }

    fn interrupt(&self, session: &VoiceSession) {
        if let Some(link) = self.routes.link(session) {
            link.output.interrupt();
        }
    }

    fn disconnect<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            self.routes.detach(session);
            Ok(())
        })
    }

    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            self.routes.close();
            Ok(())
        })
    }
}

// A caller may also control playback using the original SIP handle.
// Keep the listener independent of the lifetime of the attached channels.
#[derive(Default)]
pub(super) struct Adapters(Arc<Subscribers<Weak<Routes>>>);

impl Adapters {
    fn routes(&self) -> impl Iterator<Item = Arc<Routes>> {
        self.0
            .snapshot()
            .into_iter()
            .filter_map(|route| route.upgrade())
    }

    fn links(&self, leg: &VoiceSession) -> impl Iterator<Item = Arc<routes::Link>> {
        self.routes().filter_map(move |routes| routes.for_leg(leg))
    }

    pub(super) fn active(&self, leg: &VoiceSession) -> bool {
        self.links(leg).any(|l| l.output.active())
    }

    pub(super) fn interrupt(&self, leg: &VoiceSession) -> bool {
        let mut cancelled = false;
        for link in self.links(leg) {
            cancelled |= link.output.interrupt();
        }
        cancelled
    }

    pub(super) fn end(&self, leg: &VoiceSession) {
        for link in self.links(leg) {
            link.output.end();
        }
    }

    pub(super) async fn wait(&self, leg: &VoiceSession) -> bool {
        let mut drained = true;
        for link in self.links(leg) {
            drained &= link.output.wait().await;
        }
        drained
    }

    pub(super) fn release(&self, leg: &Arc<VoiceSession>) {
        for routes in self.routes() {
            routes.hangup(leg, false);
        }
    }
}
