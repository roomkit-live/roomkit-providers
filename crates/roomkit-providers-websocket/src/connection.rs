use super::{WebSocketRealtimeTransport, lock, wire};
use axum::{
    extract::ws::{Message, WebSocket},
    http::HeaderMap,
};
use futures_util::{
    FutureExt, SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use roomkit::{ChannelError, voice::VoiceSession};
use std::{
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, watch};

/// An upgraded connection and the HTTP headers available to its authenticator.
pub struct WebSocketConnection {
    socket: Mutex<Option<WebSocket>>,
    headers: HeaderMap,
    done: watch::Sender<bool>,
}
impl fmt::Debug for WebSocketConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebSocketConnection")
            .finish_non_exhaustive()
    }
}
impl WebSocketConnection {
    /// Wrap the socket upgraded by the application and its handshake headers.
    pub fn new(socket: WebSocket, headers: HeaderMap) -> Self {
        Self {
            socket: Mutex::new(Some(socket)),
            headers,
            done: watch::channel(false).0,
        }
    }
    /// Read the request headers while authenticating a participant.
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }
    /// Wait until the accepted transport releases its socket.
    pub async fn closed(&self) {
        let mut rx = self.done.subscribe();
        drop(rx.wait_for(|done| *done).await);
    }
    pub(super) fn take(&self) -> Result<WebSocket, ChannelError> {
        lock(&self.socket)
            .take()
            .ok_or_else(|| "WebSocket connection already accepted".into())
    }
    pub(super) fn release(&self) {
        self.done.send_replace(true);
    }
}
pub(super) struct Peer {
    pub(super) session: Arc<VoiceSession>,
    writer: AsyncMutex<SplitSink<WebSocket, Message>>,
    stop: watch::Sender<bool>,
    connection: Arc<WebSocketConnection>,
}
tokio::task_local! {static READING_PEER: Weak<Peer>;}
impl Peer {
    pub(super) fn new(
        session: Arc<VoiceSession>,
        socket: WebSocket,
        connection: Arc<WebSocketConnection>,
    ) -> (Arc<Self>, SplitStream<WebSocket>) {
        let (writer, reader) = socket.split();
        (
            Arc::new(Self {
                session,
                writer: AsyncMutex::new(writer),
                stop: watch::channel(false).0,
                connection,
            }),
            reader,
        )
    }
    pub(super) async fn send(&self, message: Message) {
        let sent = tokio::time::timeout(Duration::from_secs(5), async {
            self.writer.lock().await.send(message).await
        })
        .await;
        match sent {
            Ok(Ok(())) => return,
            Ok(Err(_)) => tracing::debug!("realtime WebSocket write failed"),
            Err(_) => tracing::warn!("realtime WebSocket write timed out"),
        }
        self.request_stop();
    }
    pub(super) fn request_stop(&self) {
        self.stop.send_replace(true);
    }
    pub(super) async fn stop(&self) {
        self.request_stop();
        if !READING_PEER
            .try_with(|peer| std::ptr::eq(peer.as_ptr(), self))
            .unwrap_or(false)
        {
            self.connection.closed().await;
        }
    }
    async fn read(&self, mut reader: SplitStream<WebSocket>, transport: &Weak<super::Inner>) {
        let mut closing = self.stop.subscribe();
        loop {
            let message = tokio::select! {
                biased;
                _ = closing.wait_for(|stop| *stop) => return,
                frame = reader.next() => frame,
            };
            let Some(Ok(message)) = message else { return };
            if matches!(message, Message::Close(_)) {
                return;
            }
            let Some(audio) = wire::audio(message) else {
                continue;
            };
            let Some(callbacks) = transport.upgrade().map(|inner| inner.audio.snapshot()) else {
                return;
            };
            for callback in callbacks {
                let result = tokio::select! {
                    biased;
                    _ = closing.wait_for(|stop| *stop) => return,
                    result = AssertUnwindSafe(async { callback(Arc::clone(&self.session), audio.clone()).await }).catch_unwind() => result,
                };
                if !matches!(result, Ok(Ok(()))) {
                    tracing::warn!("realtime WebSocket audio callback failed");
                }
            }
        }
    }
    pub(super) async fn run(
        self: Arc<Self>,
        reader: SplitStream<WebSocket>,
        transport: Weak<super::Inner>,
    ) {
        READING_PEER
            .scope(Arc::downgrade(&self), self.read(reader, &transport))
            .await;
        // Flush any automatic close reply before releasing the split halves.
        let _closed = tokio::time::timeout(Duration::from_secs(1), async {
            self.writer.lock().await.close().await
        })
        .await;
        if let Some(inner) = transport.upgrade()
            && WebSocketRealtimeTransport::remove(&inner, &self)
        {
            for callback in inner.disconnect.snapshot() {
                if catch_unwind(AssertUnwindSafe(|| callback(Arc::clone(&self.session)))).is_err() {
                    tracing::warn!("realtime WebSocket disconnect callback panicked");
                }
            }
        }
        self.connection.release();
    }
}
