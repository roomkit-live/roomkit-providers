//! The reader of a connection to the relay: buzzkit's `_read_loop`. It
//! answers the NIP-42 challenge, hands each OK to the publication it
//! answers, and each event of the subscription on; it pings the relay as
//! websockets does.

use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::SplitStream;
use futures_util::{SinkExt as _, StreamExt as _};
use nostr::JsonUtil as _;
use roomkit_providers_client::delivery::python_str;
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use super::connection::{Answer, Item, SUBSCRIPTION, Shared, Sink, closed_before_auth, wire};
use super::socket::Socket;
use crate::agent::Agent;
use crate::json::truthy;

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
        let first = tokio::time::Instant::now() + PING_INTERVAL;
        let mut keepalive = tokio::time::interval_at(first, PING_INTERVAL);
        let mut pinged = false;
        loop {
            let received = tokio::select! {
                received = self.stream.next() => received,
                _ = keepalive.tick() => {
                    if pinged {
                        self.unanswered_ping().await;
                        break;
                    }
                    pinged = true;
                    let ping = Message::Ping(Vec::new().into());
                    drop(self.sink.lock().await.send(ping).await);
                    continue;
                }
            };
            let text = match received {
                None | Some(Err(_)) => break,
                Some(Ok(Message::Text(text))) => text.as_str().to_owned(),
                Some(Ok(Message::Binary(bytes))) => String::from_utf8_lossy(&bytes).into_owned(),
                Some(Ok(Message::Close(frame))) => {
                    // The echo is sent on the next read; the connection
                    // ends after it.
                    let code = frame.map_or(1005, |frame| u16::from(frame.code));
                    wire(&self.shared).close_code.get_or_insert(code);
                    continue;
                }
                Some(Ok(Message::Pong(_))) => {
                    pinged = false;
                    continue;
                }
                Some(Ok(Message::Ping(_) | Message::Frame(_))) => continue,
            };
            if self.read(&text).await.is_err() {
                break;
            }
        }
        self.settle();
    }

    /// The end of a connection whose relay answered no ping in time:
    /// websockets' close, 1011, without waiting for its echo.
    async fn unanswered_ping(&self) {
        tracing::warn!("the relay answered no ping within 20 s, closing");
        let close = CloseFrame {
            code: CloseCode::Error,
            reason: "keepalive ping timeout".into(),
        };
        drop(
            self.sink
                .lock()
                .await
                .send(Message::Close(Some(close)))
                .await,
        );
    }

    /// Settles what waits on the connection, once it ended: the AUTH, the
    /// publications, the subscription.
    fn settle(&self) {
        let mut wire = wire(&self.shared);
        let code = wire.close_code;
        if let Some(auth) = wire.auth.take() {
            drop(auth.send(Err(closed_before_auth(code))));
        }
        wire.pending.clear();
        if let Some(subscribed) = wire.subscribed.take() {
            drop(subscribed.send(Item::Ended));
        }
    }

    /// Reads one frame of the relay. An error ends the reader, as one
    /// raised in buzzkit's ends its task.
    async fn read(&mut self, text: &str) -> Result<(), ()> {
        let Ok(Value::Array(frame)) = serde_json::from_str::<Value>(text) else {
            return Ok(());
        };
        let at = |index: usize| frame.get(index).cloned().unwrap_or(Value::Null);
        match frame.first().and_then(Value::as_str) {
            Some("EVENT") if at(1) == SUBSCRIPTION => self.handed(Item::Event(at(2))),
            Some("OK") => self.answered(&at(1), &frame),
            Some("AUTH") => return self.challenged(&at(1)).await,
            Some("CLOSED") if at(1) == SUBSCRIPTION => self.handed(Item::Ended),
            Some("NOTICE") => tracing::warn!(notice = %python_str(&at(1)), "relay NOTICE"),
            _ => {}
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
    fn answered(&self, id: &Value, frame: &[Value]) {
        let accepted = frame.get(2).is_some_and(truthy);
        let message = frame.get(3).cloned().unwrap_or_else(|| Value::from(""));
        let mut wire = wire(&self.shared);
        let id = id.as_str().unwrap_or_default();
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

    /// The relay's challenge, answered with the agent's AUTH.
    async fn challenged(&mut self, challenge: &Value) -> Result<(), ()> {
        let challenge = challenge.as_str().ok_or(())?;
        let agent = &self.agent;
        let auth = agent
            .signer
            .auth(challenge, &agent.ws_url, agent.auth_tag.as_deref());
        let auth = auth.map_err(|error| tracing::warn!(%error, "the AUTH could not be built"))?;
        wire(&self.shared).auth_id = Some(auth.id.to_hex());
        let frame = format!("[\"AUTH\",{}]", auth.as_json());
        let sent = self.sink.lock().await.send(Message::text(frame)).await;
        sent.map_err(|_| ())
    }
}
