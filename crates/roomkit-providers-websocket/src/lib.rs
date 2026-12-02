//! Participant audio and RoomKit session messages over WebSocket.
mod callbacks;
mod connection;
mod wire;
use axum::extract::ws::Message;
use callbacks::Subscribers;
use connection::Peer;
pub use connection::WebSocketConnection;
use roomkit::{
    ChannelError,
    model::Metadata,
    voice::{
        AudioReceivedCallback, TransportDisconnectCallback, VoiceAudio, VoiceBackend,
        VoiceConnection, VoiceFuture, VoiceSession,
    },
};
use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
pub use wire::{AudioFormat, MAX_INBOUND_AUDIO_FRAME_BYTES, MAX_INBOUND_MESSAGE_BYTES};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Hook called before the first audio frame. Return session metadata to accept
/// the participant or `None` to refuse the connection.
pub type Authenticate =
    Arc<dyn Fn(Arc<WebSocketConnection>) -> VoiceFuture<'static, Option<Metadata>> + Send + Sync>;
struct Inner {
    format: AudioFormat,
    auth: Option<Authenticate>,
    peers: Mutex<HashMap<String, Arc<Peer>>>,
    audio: Arc<Subscribers<AudioReceivedCallback>>,
    disconnect: Arc<Subscribers<TransportDisconnectCallback>>,
}
impl Drop for Inner {
    fn drop(&mut self) {
        for peer in lock(&self.peers).values() {
            peer.request_stop();
        }
    }
}
/// A transport shared by any number of realtime participants.
#[derive(Clone)]
pub struct WebSocketRealtimeTransport(Arc<Inner>);
impl fmt::Debug for WebSocketRealtimeTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebSocketRealtimeTransport")
            .field("format", &self.0.format)
            .finish_non_exhaustive()
    }
}
impl Default for WebSocketRealtimeTransport {
    fn default() -> Self {
        Self::new(AudioFormat::Binary, None)
    }
}
impl WebSocketRealtimeTransport {
    /// Select the outbound PCM encoding and optional connection authenticator.
    pub fn new(format: AudioFormat, authenticate: Option<Authenticate>) -> Self {
        Self(Arc::new(Inner {
            format,
            auth: authenticate,
            peers: Mutex::default(),
            audio: Arc::default(),
            disconnect: Arc::default(),
        }))
    }
    /// Encoding used when delivering model audio to the client.
    pub fn audio_format(&self) -> AudioFormat {
        self.0.format
    }
    /// Authenticate an upgraded socket, attach it to one session and read PCM.
    ///
    /// # Errors
    /// The authenticator refused the connection, the socket was claimed already,
    /// or this session already owns a connection.
    pub async fn accept(
        &self,
        session: Arc<VoiceSession>,
        connection: Arc<WebSocketConnection>,
    ) -> Result<(), ChannelError> {
        let metadata = self.authenticate(&connection).await?;
        let mut peers = lock(&self.0.peers);
        if peers.contains_key(&session.id) {
            return Err("session already has a WebSocket".into());
        }
        let socket = connection.take()?;
        if let Some(metadata) = metadata {
            lock(&session.metadata).extend(metadata);
        }
        let (peer, reader) = Peer::new(session, socket, connection);
        peers.insert(peer.session.id.clone(), Arc::clone(&peer));
        tokio::spawn(peer.run(reader, Arc::downgrade(&self.0)));
        Ok(())
    }
    async fn authenticate(
        &self,
        connection: &Arc<WebSocketConnection>,
    ) -> Result<Option<Metadata>, ChannelError> {
        let Some(check) = &self.0.auth else {
            return Ok(None);
        };
        match check(Arc::clone(connection)).await {
            Ok(Some(metadata)) => Ok(Some(metadata)),
            Ok(None) => Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Authentication rejected",
            )
            .into()),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|cause| cause.kind() == std::io::ErrorKind::PermissionDenied) =>
            {
                Err(error)
            }
            Err(_) => {
                tracing::warn!("WebSocket authentication callback failed");
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Authentication failed",
                )
                .into())
            }
        }
    }
    fn peer(&self, session: &VoiceSession) -> Option<Arc<Peer>> {
        lock(&self.0.peers)
            .get(&session.id)
            .filter(|p| std::ptr::eq(p.session.as_ref(), session))
            .cloned()
    }
    fn remove(inner: &Inner, peer: &Arc<Peer>) -> bool {
        let mut peers = lock(&inner.peers);
        if peers
            .get(&peer.session.id)
            .is_some_and(|current| Arc::ptr_eq(current, peer))
        {
            peers.remove(&peer.session.id);
            return true;
        }
        false
    }
}
impl VoiceBackend for WebSocketRealtimeTransport {
    fn name(&self) -> &'static str {
        "WebSocketRealtimeTransport"
    }
    fn accept<'a>(&'a self, _: &'a VoiceSession, _: VoiceConnection) -> VoiceFuture<'a> {
        Box::pin(async {
            Err("WebSocket readers require a shared session; use accept_shared".into())
        })
    }
    fn accept_shared(
        &self,
        session: Arc<VoiceSession>,
        connection: VoiceConnection,
    ) -> VoiceFuture<'_> {
        Box::pin(async move {
            let connection = connection
                .downcast::<WebSocketConnection>()
                .map_err(|_| "expected an upgraded WebSocketConnection")?;
            self.accept(session, connection).await
        })
    }
    fn send_audio<'a>(
        &'a self,
        session: &'a VoiceSession,
        audio: VoiceAudio<'a>,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let VoiceAudio::Bytes(data) = audio
                && let Some(peer) = self.peer(session)
            {
                peer.send(self.0.format.frame(data)).await;
            }
            Ok(())
        })
    }
    fn send_message<'a>(&'a self, session: &'a VoiceSession, message: Metadata) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(peer) = self.peer(session) {
                peer.send(Message::Text(serde_json::to_string(&message)?.into()))
                    .await;
            }
            Ok(())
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
    fn disconnect<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(peer) = self.peer(session) {
                peer.stop().await;
            }
            Ok(())
        })
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            let peers: Vec<_> = lock(&self.0.peers).values().cloned().collect();
            futures_util::future::join_all(peers.iter().map(|peer| peer.stop())).await;
            Ok(())
        })
    }
}
