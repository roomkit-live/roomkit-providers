//! The reader of a connection to the relay: buzzkit's `_read_loop`. It
//! answers the NIP-42 challenge, hands each OK to the publication it
//! answers, and each event of the subscription on; it pings the relay as
//! websockets does. A frame buzzkit's reader fails on ends it, as it ends
//! buzzkit's ([`super::frame`]).

use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::SplitStream;
use futures_util::{SinkExt as _, StreamExt as _};
use nostr::JsonUtil as _;
use roomkit_providers_client::delivery::python_str;
use serde_json::Value;
use tokio_tungstenite::tungstenite::error::CapacityError;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Error, Message};

use super::closed::Close;
use super::connection::{Answer, Item, Shared, Sink, closed_before_auth, wire};
use super::frame::{self, Known, Read};
use super::socket::Socket;
use crate::agent::Agent;

/// How often the relay is pinged, and how long its pong may take:
/// websockets' `ping_interval` and `ping_timeout`.
const PING_INTERVAL: Duration = Duration::from_secs(20);

/// The connection's reader: buzzkit's `_read_loop`.
pub(super) struct Reader {
    stream: SplitStream<Socket>,
    sink: Sink,
    shared: Shared,
    agent: Arc<Agent>,
}

impl Reader {
    pub(super) const fn new(
        stream: SplitStream<Socket>,
        sink: Sink,
        shared: Shared,
        agent: Arc<Agent>,
    ) -> Self {
        Self {
            stream,
            sink,
            shared,
            agent,
        }
    }

    pub(super) async fn run(mut self) {
        let failure = self.read_until_ended().await;
        if let Some(words) = &failure {
            tracing::warn!(error = %words, "the relay sent a frame buzzkit's reader fails on: the connection's subscription ends");
        }
        self.settle(failure);
    }

    /// Reads the relay's frames until the connection ends, or a frame
    /// fails the reader: the words of that failure.
    async fn read_until_ended(&mut self) -> Option<String> {
        let first = tokio::time::Instant::now() + PING_INTERVAL;
        let mut keepalive = tokio::time::interval_at(first, PING_INTERVAL);
        let mut pinged = false;
        loop {
            let received = tokio::select! {
                received = self.stream.next() => received,
                _ = keepalive.tick() => {
                    if pinged {
                        self.unanswered_ping().await;
                        return None;
                    }
                    pinged = true;
                    let ping = Message::Ping(Vec::new().into());
                    drop(self.sink.lock().await.send(ping).await);
                    continue;
                }
            };
            let text = match received {
                Some(Err(Error::Capacity(CapacityError::MessageTooLong { size, max_size }))) => {
                    self.too_large(size, max_size).await;
                    return None;
                }
                None | Some(Err(_)) => return None,
                Some(Ok(Message::Text(text))) => text.as_str().to_owned(),
                Some(Ok(Message::Binary(bytes))) => String::from_utf8_lossy(&bytes).into_owned(),
                Some(Ok(Message::Close(frame))) => {
                    // The echo is sent on the next read; the connection
                    // ends after it.
                    let close = frame.map_or_else(
                        || Close::new(1005, ""),
                        |frame| Close::new(u16::from(frame.code), frame.reason.as_str()),
                    );
                    let mut wire = wire(&self.shared);
                    wire.close_code.get_or_insert(close.code);
                    wire.closes.received(close);
                    continue;
                }
                Some(Ok(Message::Pong(_))) => {
                    pinged = false;
                    continue;
                }
                Some(Ok(Message::Ping(_) | Message::Frame(_))) => continue,
            };
            if let Err(failure) = self.read(&text).await {
                return failure;
            }
        }
    }

    /// The end of a connection whose relay answered no ping in time:
    /// websockets' close, 1011, without waiting for its echo.
    async fn unanswered_ping(&self) {
        tracing::warn!("the relay answered no ping within 20 s, closing");
        self.closing(CloseCode::Error, "keepalive ping timeout")
            .await;
    }

    /// The end of a connection whose relay sent a frame past the limit:
    /// websockets' close, 1009, in its words.
    async fn too_large(&self, size: usize, limit: usize) {
        let reason = format!("frame with {size} bytes exceeds limit of {limit} bytes");
        tracing::warn!(%reason, "the relay sent a frame past the limit, closing");
        wire(&self.shared).close_code.get_or_insert(1009);
        self.closing(CloseCode::Size, &reason).await;
    }

    /// Sends the client's close, of `code` and `reason`, recorded where it
    /// went out.
    async fn closing(&self, code: CloseCode, reason: &str) {
        let close = CloseFrame {
            code,
            reason: reason.to_owned().into(),
        };
        let sent = self
            .sink
            .lock()
            .await
            .send(Message::Close(Some(close)))
            .await;
        if sent.is_ok() {
            let close = Close::new(u16::from(code), reason);
            wire(&self.shared).closes.sent(close);
        }
    }

    /// Settles what waits on the connection, once it ended: the AUTH, with
    /// the words of the `failure` that ended the reader where one did, the
    /// publications, the subscription. Where no frame failed the reader,
    /// the connection itself ended, and a send on it is refused.
    fn settle(&self, failure: Option<String>) {
        let mut wire = wire(&self.shared);
        if failure.is_none() {
            wire.closes.ended();
        }
        let code = wire.close_code;
        if let Some(auth) = wire.auth.take() {
            let words = failure.unwrap_or_else(|| closed_before_auth(code));
            drop(auth.send(Err(words)));
        }
        wire.pending.clear();
        if let Some(subscribed) = wire.subscribed.take() {
            drop(subscribed.send(Item::Ended));
        }
    }

    /// Reads one frame of the relay. It ends the reader where the
    /// connection ended (`None`), or where the frame fails it (its words).
    async fn read(&mut self, text: &str) -> Result<(), Option<String>> {
        let known = {
            let wire = wire(&self.shared);
            Known {
                subscribed: wire.subscribed.is_some(),
                pending: !wire.pending.is_empty(),
            }
        };
        match frame::read(text, known) {
            Read::Skipped => {}
            Read::Event(event) => self.handed(Item::Event(event)),
            Read::Answered {
                id,
                accepted,
                message,
            } => self.answered(&id, accepted, message),
            Read::Challenged(challenge) => return self.challenged(&challenge).await,
            Read::Closed => self.handed(Item::Ended),
            Read::Notice(notice) => tracing::warn!(notice = %python_str(&notice), "relay NOTICE"),
            Read::Failed(words) => return Err(Some(words)),
        }
        Ok(())
    }

    fn handed(&self, item: Item) {
        if let Some(subscribed) = &wire(&self.shared).subscribed {
            drop(subscribed.send(item));
        }
    }

    /// An OK: the AUTH's settles the connection, another the publication it
    /// answers.
    fn answered(&self, id: &Value, accepted: bool, message: Value) {
        let Some(id) = id.as_str() else { return };
        let mut wire = wire(&self.shared);
        if wire.auth_id.as_deref() == Some(id) {
            let settled = if accepted {
                Ok(())
            } else {
                let reason = python_str(&message);
                tracing::error!(%reason, "NIP-42 auth rejected");
                Err(format!("NIP-42 auth rejected: {reason}"))
            };
            if let Some(auth) = wire.auth.take() {
                drop(auth.send(settled));
            }
            return;
        }
        if let Some(pending) = wire.pending.remove(id) {
            drop(pending.send(Answer { accepted, message }));
        }
    }

    /// The relay's challenge, answered with the agent's AUTH: the reader
    /// fails where the AUTH cannot be built, as buzzkit's fails where its
    /// native code raises, and ends where it cannot be sent.
    async fn challenged(&mut self, challenge: &str) -> Result<(), Option<String>> {
        let agent = &self.agent;
        let auth = agent
            .signer
            .auth(challenge, &agent.ws_url, agent.auth_tag.as_deref());
        let auth = auth.map_err(Some)?;
        wire(&self.shared).auth_id = Some(auth.id.to_hex());
        let frame = format!("[\"AUTH\",{}]", auth.as_json());
        let sent = self.sink.lock().await.send(Message::text(frame)).await;
        sent.map_err(|_| None)
    }
}
