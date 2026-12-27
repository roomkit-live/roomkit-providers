//! Provider-specific behavior on a shared realtime connection.
use super::{Event, Reopening, Result, Socket, Transport, send};
use futures_util::StreamExt;
use roomkit::voice::VoiceSession;
use serde_json::Value;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

pub trait Protocol<S: Transport = Socket>: Send + 'static {
    type Action: Send;
    /// How to go on with the session over another socket, the vendor having
    /// closed this one with `code` or about to. `None` ends the session.
    fn reopen(&mut self, _code: Option<u16>) -> Option<Reopening<S>> {
        None
    }
    /// Whether the vendor announced the end of this socket and nothing would be
    /// cut by leaving it now.
    fn leaving(&self) -> bool {
        false
    }
    /// The service's terminal cause, reported only once the session id is free.
    fn terminal_error(&self) -> Option<(String, String)> {
        None
    }
    /// Finalize work interrupted by the loss of an active socket. Called once
    /// before attempting recovery, so the next socket can use the final state.
    fn cut(&mut self) -> Vec<Event> {
        Vec::new()
    }
    /// Whether an action sent between two sockets is microphone audio, which
    /// waits for the next one without holding its caller.
    fn is_audio(_action: &Self::Action) -> bool {
        false
    }
    /// Next protocol-generated write, for example a playback acknowledgement.
    /// A fresh deadline is read after each frame, command or callback.
    fn scheduled(&self) -> Option<(tokio::time::Instant, Self::Action)> {
        None
    }
    /// A frame to send for each missing interval of microphone audio.
    /// The timer starts after setup and resets on every microphone write.
    fn silence(&self) -> Option<(Duration, Value)> {
        None
    }
    /// Additional session-level events when recovery is impossible. The lost
    /// socket has already been handled by [`Self::cut`].
    fn failed(&mut self) -> Vec<Event> {
        Vec::new()
    }
    /// End a billable session before closing its socket on local hangup.
    /// The worker bounds this handshake and delivery of any final usage.
    fn finish(
        &mut self,
        _socket: &mut S,
        _session: &VoiceSession,
    ) -> impl Future<Output = Vec<Event>> + Send {
        std::future::ready(Vec::new())
    }
    /// Optional events from an auxiliary stream. Polled alongside the main socket.
    fn background(&mut self) -> impl Future<Output = Vec<Event>> + Send {
        std::future::pending()
    }
    fn write(
        &mut self,
        socket: &mut S,
        action: Self::Action,
    ) -> impl Future<Output = Result<()>> + Send;
    fn receive(&mut self, session: &VoiceSession, message: S::Frame) -> Result<Vec<Event>>;
}

/// Send the initial `session.update` and wait for its acknowledgement.
/// The updated session ID takes precedence over the one announced at creation.
/// The caller supplies the provider's error formatting and redaction.
///
/// # Errors
/// Returns a transport or decoding error, a rejected update, or an early close.
pub async fn update_session(
    mut socket: Socket,
    update: &Value,
    closed: &'static str,
    reject: impl FnOnce(&Value) -> roomkit::ChannelError,
) -> Result<(Socket, Option<String>)> {
    send(&mut socket, update).await?;
    let mut created = None;
    while let Some(frame) = socket.next().await.transpose()? {
        let raw = match frame {
            Message::Text(raw) => raw,
            Message::Close(_) => break,
            Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
                continue;
            }
        };
        let event: Value = serde_json::from_str(&raw)?;
        let id = || {
            event
                .pointer("/session/id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        match event.get("type").and_then(Value::as_str) {
            Some("session.created") => created = id(),
            Some("session.updated") => return Ok((socket, id().or(created))),
            Some("error") => {
                let error = reject(event.get("error").unwrap_or(&Value::Null));
                // The session worker never takes ownership of a rejected socket.
                let _closed =
                    tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
                return Err(error);
            }
            _ => {}
        }
    }
    Err(closed.into())
}
