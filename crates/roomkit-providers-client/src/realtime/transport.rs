//! A bidirectional realtime connection. The session owns all reads and writes.
use super::{Result, Socket, send};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;

/// A delivery to the protocol or the remote close code.
#[derive(Debug)]
pub enum Incoming<T> {
    Frame(T),
    Closed(Option<u16>),
}

/// Session transport shared by WebSocket and HTTP/2 event streams.
pub trait Transport: Send + 'static {
    type Frame: Send;

    /// Read one frame. Must tolerate cancellation when a command arrives.
    fn read(&mut self) -> impl Future<Output = Result<Incoming<Self::Frame>>> + Send;
    /// Acknowledge a peer close outside the cancellable read.
    fn acknowledge_close(&mut self) -> impl Future<Output = ()> + Send {
        std::future::ready(())
    }
    /// Write a JSON event, including any silence requested by the protocol.
    fn send_json(&mut self, value: &Value) -> impl Future<Output = Result<()>> + Send;
    /// Release the connection after the protocol's final handshake.
    fn shutdown(&mut self) -> impl Future<Output = ()> + Send;
}

impl Transport for Socket {
    type Frame = Message;

    async fn read(&mut self) -> Result<Incoming<Message>> {
        match self.next().await.transpose()? {
            Some(Message::Close(frame)) => {
                Ok(Incoming::Closed(frame.map(|frame| frame.code.into())))
            }
            None => Ok(Incoming::Closed(None)),
            Some(frame) => Ok(Incoming::Frame(frame)),
        }
    }

    async fn acknowledge_close(&mut self) {
        let _flushed = self.flush().await;
    }

    async fn send_json(&mut self, value: &Value) -> Result<()> {
        send(self, value).await
    }

    async fn shutdown(&mut self) {
        let _closed = self.close(None).await;
    }
}

/// Replay media received while waiting for a session acknowledgement. Only
/// the session worker reads this transport after setup, preserving wire order.
pub struct PreparedSocket {
    /// The established socket for protocol writes.
    pub socket: Socket,
    frames: std::collections::VecDeque<Message>,
    bytes: usize,
}

impl PreparedSocket {
    pub fn new(socket: Socket) -> Self {
        Self {
            socket,
            frames: std::collections::VecDeque::new(),
            bytes: 0,
        }
    }

    /// Buffer a pre-acknowledgement frame. Bound empty frames as well as bytes.
    ///
    /// # Errors
    /// An unacknowledged session cannot buffer more than 4 MiB or 1024 frames.
    pub fn defer(&mut self, frame: Message) -> Result<()> {
        self.bytes = self.bytes.saturating_add(frame.len());
        if self.bytes > 4 * 1024 * 1024 || self.frames.len() >= 1024 {
            return Err("Too much data before realtime session acknowledgement".into());
        }
        self.frames.push_back(frame);
        Ok(())
    }
}

impl Transport for PreparedSocket {
    type Frame = Message;
    async fn read(&mut self) -> Result<Incoming<Message>> {
        if let Some(frame) = self.frames.pop_front() {
            return Ok(Incoming::Frame(frame));
        }
        self.socket.read().await
    }
    async fn acknowledge_close(&mut self) {
        self.socket.acknowledge_close().await;
    }
    async fn send_json(&mut self, value: &Value) -> Result<()> {
        send(&mut self.socket, value).await
    }
    async fn shutdown(&mut self) {
        self.socket.shutdown().await;
    }
}

impl std::fmt::Debug for PreparedSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedSocket")
            .field("queued_bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}
