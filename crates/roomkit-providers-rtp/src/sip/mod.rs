//! SIP calls over UDP and G.711 or G.722 media for direct calls and PBX extensions.
pub use crate::media::SipAudioOptions;
mod auth;
pub use auth::{AuthResolver, SipDigestAuth};
mod media;
mod options;
pub use options::{DialOptions, SipVoiceBackendOptions};
mod realtime;
pub use realtime::SipRealtimeTransport;
mod registration;
mod route;
pub use registration::RegisterOptions;
mod signaling;
mod transfer;
pub use transfer::TransferOptions;
mod video;
pub use video::{SipVideoBackend, SipVideoBackendOptions};
mod worker;

use super::{Digit, Ready, RtpVoiceBackend, Subscribers, Unsubscribe, lock};
use roomkit::{
    ChannelError,
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    voice::{
        AudioChunk, AudioReceivedCallback, SendDtmfOptions, VoiceAudio, VoiceBackend,
        VoiceCapability, VoiceFuture, VoiceSession,
    },
};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

struct Dial {
    to: String,
    from: String,
    peer: SocketAddr,
    options: DialOptions,
    result: oneshot::Sender<Result<Arc<VoiceSession>, ChannelError>>,
}

enum Command {
    Dial(Box<Dial>),
    Transfer(transfer::Request),
    Register(Box<registration::Account>),
    Hangup(
        Arc<VoiceSession>,
        Option<String>,
        oneshot::Sender<Result<(), ChannelError>>,
    ),
    Close,
}

struct Server {
    address: SocketAddr,
    commands: mpsc::Sender<Command>,
    task: JoinHandle<()>,
}

/// Nonblocking credential lookup. A missing password permits static lookup.
/// A failed lookup rejects the request.
pub type AsyncAuthResolver =
    Arc<dyn Fn(String) -> VoiceFuture<'static, Option<String>> + Send + Sync>;

/// Inspect a new INVITE after authentication and before opening media.
/// The bytes contain the SIP request without authorization headers. Return
/// no decision to accept or a 4xx/5xx status and reason to decline.
pub type InviteFilter =
    Arc<dyn Fn(SocketAddr, Vec<u8>) -> VoiceFuture<'static, Option<(u16, String)>> + Send + Sync>;

#[derive(Default)]
struct Events {
    resolver: Mutex<Option<AsyncAuthResolver>>,
    filter: Mutex<Option<InviteFilter>>,
    calls: Arc<Subscribers<Ready>>,
    disconnected: Arc<Subscribers<Ready>>,
    realtime: realtime::Adapters,
}

/// RoomKit voice transport for direct calls. A single signaling task owns
/// the dialogs, including pending dials and their reserved media ports.
#[derive(Default)]
pub struct SipVoiceBackend {
    options: SipVoiceBackendOptions,
    rtp: Arc<RtpVoiceBackend>,
    events: Arc<Events>,
    server: Mutex<Option<Server>>,
    lifecycle: Arc<tokio::sync::Mutex<()>>,
}

impl SipVoiceBackend {
    /// Construct a backend without opening sockets.
    pub fn new(options: SipVoiceBackendOptions) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }
    /// Bind signaling and return the actual local address.
    ///
    /// # Errors
    /// Returns an error for unsupported media settings or an unavailable socket.
    pub async fn start(&self) -> Result<SocketAddr, ChannelError> {
        let _guard = self.lifecycle.lock().await;
        self.options.validate()?;
        let mut server = lock(&self.server);
        if let Some(active) = server.as_ref() {
            if active.task.is_finished() {
                return Err("SIP worker exited, close the backend before restarting".into());
            }
            return Ok(active.address);
        }
        let active = worker::start(
            self.options.clone(),
            Arc::clone(&self.rtp),
            Arc::clone(&self.events),
        )?;
        let address = active.address;
        *server = Some(active);
        Ok(address)
    }

    /// Look up inbound accounts at call time. A missing result falls back to the static table.
    pub fn set_auth_resolver(&self, resolver: Option<AuthResolver>) {
        self.set_async_auth_resolver(resolver.map(|lookup| -> AsyncAuthResolver {
            Arc::new(
                move |user: String| -> VoiceFuture<'static, Option<String>> {
                    Box::pin(std::future::ready(Ok(lookup(&user))))
                },
            )
        }));
    }
    /// Set or replace the credential lookup, including the synchronous one.
    pub fn set_async_auth_resolver(&self, resolver: Option<AsyncAuthResolver>) {
        *lock(&self.events.resolver) = resolver;
    }
    /// Replace the pre-answer filter. A failed or timed-out filter rejects the call.
    pub fn set_invite_filter(&self, filter: Option<InviteFilter>) {
        *lock(&self.events.filter) = filter;
    }
    /// Whether inbound calls require a Digest response.
    pub fn has_auth(&self) -> bool {
        !self.options.auth_users.is_empty() || lock(&self.events.resolver).is_some()
    }

    /// Route each incoming or outgoing call before session-ready observers run.
    pub fn on_call(&self, callback: Ready) -> Unsubscribe {
        self.events.calls.add(callback)
    }

    /// Register a remote hangup callback.
    pub fn on_call_disconnected(&self, callback: Ready) -> Unsubscribe {
        self.events.disconnected.add(callback)
    }

    /// End this dialog, optionally including an RFC 3326 Reason header on BYE.
    pub fn disconnect_with_reason<'a>(
        &'a self,
        session: &'a VoiceSession,
        reason: Option<String>,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if reason
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.chars().any(char::is_control))
            {
                return Err("invalid SIP Reason header".into());
            }
            let Some(active) = self.rtp.call(session) else {
                return Ok(());
            };
            let (done, rx) = oneshot::channel();
            self.commands()?
                .send(Command::Hangup(Arc::clone(&active.session), reason, done))
                .await
                .map_err(|_| "SIP backend is stopped")?;
            rx.await?
        })
    }

    fn commands(&self) -> Result<mpsc::Sender<Command>, ChannelError> {
        lock(&self.server)
            .as_ref()
            .map(|s| s.commands.clone())
            .ok_or_else(|| "SIP backend is stopped".into())
    }

    /// Invite a peer and wait for its final response. Dropping this future
    /// cancels an outstanding invitation.
    ///
    /// # Errors
    /// Fails for unsupported options, unavailable media, rejection, timeout or shutdown.
    pub async fn dial(
        &self,
        to_uri: &str,
        from_uri: &str,
        proxy_addr: SocketAddr,
        options: DialOptions,
    ) -> Result<Arc<VoiceSession>, ChannelError> {
        let (result, rx) = oneshot::channel();
        let dial = Dial {
            to: to_uri.into(),
            from: from_uri.into(),
            peer: proxy_addr,
            options,
            result,
        };
        self.commands()?
            .send(Command::Dial(Box::new(dial)))
            .await
            .map_err(|_| "SIP backend is stopped")?;
        rx.await?
    }
}

impl VoiceBackend for SipVoiceBackend {
    fn name(&self) -> &'static str {
        if self.rtp.video.get().is_some() {
            "SIP-AV"
        } else {
            "SIP"
        }
    }
    fn capabilities(&self) -> VoiceCapability {
        self.rtp.capabilities()
    }
    fn connect<'a>(
        &'a self,
        _room: &'a RoomId,
        _participant: &'a ParticipantId,
        _channel: &'a ChannelId,
        metadata: Option<Metadata>,
    ) -> VoiceFuture<'a, Arc<VoiceSession>> {
        Box::pin(async move {
            let id = metadata
                .as_ref()
                .and_then(|m| m.get("session_id"))
                .and_then(serde_json::Value::as_str)
                .ok_or("SIP requires metadata.session_id")?;
            self.get_session(id)
                .ok_or_else(|| "unknown SIP session".into())
        })
    }
    fn on_session_ready(&self, callback: Ready) -> Option<Unsubscribe> {
        self.rtp.on_session_ready(callback)
    }
    fn on_audio_received(&self, callback: AudioReceivedCallback) -> Option<Unsubscribe> {
        self.rtp.on_audio_received(callback)
    }
    fn on_dtmf_received(&self, callback: Digit) -> Option<Unsubscribe> {
        self.rtp.on_dtmf_received(callback)
    }
    fn on_client_disconnected(&self, callback: Ready) -> Option<Unsubscribe> {
        Some(self.on_call_disconnected(callback))
    }
    fn get_session(&self, id: &str) -> Option<Arc<VoiceSession>> {
        self.rtp.get_session(id)
    }
    fn list_sessions(&self, room: &RoomId) -> Vec<Arc<VoiceSession>> {
        self.rtp.list_sessions(room)
    }
    fn send_dtmf(
        &self,
        session: &VoiceSession,
        digit: char,
        options: SendDtmfOptions,
    ) -> Result<(), ChannelError> {
        self.rtp.send_dtmf(session, digit, options)
    }
    fn send_audio_sync(
        self: Arc<Self>,
        session: Arc<VoiceSession>,
        chunk: AudioChunk,
    ) -> Result<(), ChannelError> {
        Arc::clone(&self.rtp).send_audio_sync(session, chunk)
    }
    fn send_audio<'a>(
        &'a self,
        session: &'a VoiceSession,
        audio: VoiceAudio<'a>,
    ) -> VoiceFuture<'a> {
        self.rtp.send_audio(session, audio)
    }
    fn is_playing(&self, session: &VoiceSession) -> bool {
        self.rtp.is_playing(session) || self.events.realtime.active(session)
    }
    fn interrupt(&self, session: &VoiceSession) {
        self.events.realtime.interrupt(session);
        self.rtp.interrupt(session);
    }
    fn cancel_audio<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a, bool> {
        Box::pin(async move {
            let active = self.events.realtime.interrupt(session);
            Ok(self.rtp.cancel_audio(session).await? || active)
        })
    }
    fn end_of_response(&self, session: &VoiceSession) {
        self.events.realtime.end(session);
    }
    fn wait_playback<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a, bool> {
        Box::pin(async move {
            Ok(self.events.realtime.wait(session).await && self.rtp.wait_playback(session).await?)
        })
    }
    fn disconnect<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a> {
        self.disconnect_with_reason(session, None)
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            let guard = Arc::clone(&self.lifecycle).lock_owned().await;
            let server = lock(&self.server).take();
            if let Some(server) = server {
                // Even if the caller drops close(), a new start must wait
                // for the old worker to finish draining the RTP sessions.
                tokio::spawn(async move {
                    let _guard = guard;
                    drop(server.commands.send(Command::Close).await);
                    server.task.await
                })
                .await??;
            }
            Ok(())
        })
    }
}

impl std::fmt::Debug for SipVoiceBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SipVoiceBackend")
            .field("running", &lock(&self.server).is_some())
            .field("rtp", &self.rtp)
            .finish_non_exhaustive()
    }
}
