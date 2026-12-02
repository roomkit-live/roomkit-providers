//! One connection to the relay's WebSocket: buzzkit's `connect`, its
//! reader, `publish` and `subscribe`. The reader answers the NIP-42
//! challenge, hands each OK to the publication it answers, and each event
//! of the subscription on.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt as _, StreamExt as _};
use nostr::{Event, JsonUtil as _};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use super::pace::{ANSWER_TIMEOUT, Awaited, Pace};
use super::reach::Reach;
use super::socket::{Socket, dial};
use crate::agent::Agent;
use crate::json::truthy;
use roomkit_providers_client::delivery::python_str;

/// The one subscription buzzkit makes: its id.
const SUBSCRIPTION: &str = "sub";

/// How often the relay is pinged, and how long its pong may take:
/// websockets' `ping_interval` and `ping_timeout`.
const PING_INTERVAL: Duration = Duration::from_secs(20);

/// How long a close waits for the relay's echo: websockets'
/// `close_timeout`.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);

/// What buzzkit's `TimeoutError` says: nothing, its type's name standing
/// for it.
pub(crate) const TIMED_OUT: &str = "TimeoutError";

/// What the subscription receives.
#[derive(Debug)]
pub(crate) enum Item {
    /// An event the relay sent on it.
    Event(Value),
    /// Its end: the relay closed it (`CLOSED`), or the connection ended.
    Ended,
}

/// The relay's answer to a publication: whether it accepted the event, and
/// what it said.
#[derive(Debug)]
pub(crate) struct Answer {
    pub(crate) accepted: bool,
    pub(crate) message: Value,
}

/// Why a connection was not made: buzzkit's words, and the code the relay
/// closed it with, where it closed it before the AUTH was accepted.
#[derive(Debug)]
pub(crate) struct Unmade {
    pub(crate) words: String,
    pub(crate) close_code: Option<u16>,
}

type Sink = Arc<tokio::sync::Mutex<SplitSink<Socket, Message>>>;

/// What the reader and the connection share.
#[derive(Default)]
struct Wire {
    /// The id of the AUTH sent, which an OK answers.
    auth_id: Option<String>,
    /// The connection's wait for the AUTH's answer, settled once.
    auth: Option<oneshot::Sender<Result<(), String>>>,
    /// The publications that wait for their OK, by event id.
    pending: HashMap<String, oneshot::Sender<Answer>>,
    /// The subscription, once asked.
    subscribed: Option<mpsc::UnboundedSender<Item>>,
    /// The code of the close that ended the connection: the relay's, or the
    /// client's, where one ended it.
    close_code: Option<u16>,
}

type Shared = Arc<Mutex<Wire>>;

fn wire(shared: &Shared) -> std::sync::MutexGuard<'_, Wire> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A connection to the relay, authenticated.
pub(crate) struct Connection {
    sink: Sink,
    shared: Shared,
    reader: Mutex<Option<JoinHandle<()>>>,
    items: tokio::sync::Mutex<mpsc::UnboundedReceiver<Item>>,
    items_sender: mpsc::UnboundedSender<Item>,
}

impl Connection {
    /// Opens the relay's WebSocket as `agent`, and authenticates: buzzkit's
    /// `connect`.
    ///
    /// # Errors
    ///
    /// The words of what buzzkit raises: the WebSocket not opened, the AUTH
    /// refused (`NIP-42 auth rejected: <reason>`), the connection closed
    /// before it was accepted, no answer in time (`TimeoutError`).
    pub(crate) async fn connect(
        agent: &Arc<Agent>,
        pace: &Pace,
        reach: &Reach,
    ) -> Result<Arc<Self>, Unmade> {
        let socket = dial(&agent.ws_url, reach).await.map_err(|words| Unmade {
            words,
            close_code: None,
        })?;
        let (sink, stream) = socket.split();
        let sink: Sink = Arc::new(tokio::sync::Mutex::new(sink));
        let (settled, auth) = oneshot::channel();
        let shared: Shared = Arc::new(Mutex::new(Wire {
            auth: Some(settled),
            ..Wire::default()
        }));
        let reader = Reader {
            stream,
            sink: Arc::clone(&sink),
            shared: Arc::clone(&shared),
            agent: Arc::clone(agent),
        };
        let (items_sender, items) = mpsc::unbounded_channel();
        let connection = Arc::new(Self {
            sink,
            shared,
            reader: Mutex::new(Some(tokio::spawn(reader.run()))),
            items: tokio::sync::Mutex::new(items),
            items_sender,
        });
        let authenticated = tokio::select! {
            settled = auth => settled.unwrap_or_else(|_| Err(connection.closed_before_auth())),
            () = (pace.unanswered)(Awaited::Auth, ANSWER_TIMEOUT) => Err(TIMED_OUT.to_owned()),
        };
        match authenticated {
            Ok(()) => Ok(connection),
            Err(words) => {
                let close_code = connection.close_code();
                connection.close().await;
                Err(Unmade { words, close_code })
            }
        }
    }

    /// buzzkit's words of a connection closed before its AUTH was accepted.
    fn closed_before_auth(&self) -> String {
        closed_before_auth(self.close_code())
    }

    /// The code of the close that ended the connection, where one did:
    /// buzzkit's `close_code`.
    pub(crate) fn close_code(&self) -> Option<u16> {
        wire(&self.shared).close_code
    }

    /// Publishes `event` and waits for the relay's OK: buzzkit's
    /// `publish`.
    ///
    /// # Errors
    ///
    /// The event not sent, the connection ended before its answer, or no
    /// answer in time (`TimeoutError`).
    pub(crate) async fn publish(&self, event: &Event, pace: &Pace) -> Result<Answer, String> {
        let id = event.id.to_hex();
        let (answered, answer) = oneshot::channel();
        wire(&self.shared).pending.insert(id.clone(), answered);
        let frame = format!("[\"EVENT\",{}]", event.as_json());
        self.send(frame).await?;
        tokio::select! {
            answer = answer => answer.map_err(|_| "the connection to the relay is closed".to_owned()),
            () = (pace.unanswered)(Awaited::Event(id), ANSWER_TIMEOUT) => Err(TIMED_OUT.to_owned()),
        }
    }

    /// Subscribes to the events of `kinds` in the channel `channel_id`:
    /// buzzkit's `subscribe_channel`, its `REQ`.
    pub(crate) async fn subscribe(&self, kinds: &[u16], channel_id: &str) -> Result<(), String> {
        wire(&self.shared).subscribed = Some(self.items_sender.clone());
        let filter = serde_json::json!({"kinds": kinds, "#h": [channel_id]});
        let frame = serde_json::json!(["REQ", SUBSCRIPTION, filter]);
        self.send(frame.to_string()).await
    }

    /// The next item of the subscription: `None` where the connection is
    /// gone.
    pub(crate) async fn next(&self) -> Item {
        self.items.lock().await.recv().await.unwrap_or(Item::Ended)
    }

    /// Ends the subscription (`CLOSE`), where the connection still takes
    /// it.
    pub(crate) async fn unsubscribe(&self) {
        wire(&self.shared).subscribed = None;
        let frame = serde_json::json!(["CLOSE", SUBSCRIPTION]);
        let _unsent = self.send(frame.to_string()).await;
    }

    /// The end of a connection whose subscription ended: its `CLOSE`, where
    /// the connection still takes it, then its close.
    pub(crate) async fn ended(&self) {
        self.unsubscribe().await;
        self.close().await;
    }

    /// Closes the connection, normally, and waits for the relay's echo, 10
    /// seconds at most: buzzkit's `close`.
    pub(crate) async fn close(&self) {
        let close = CloseFrame {
            code: CloseCode::Normal,
            reason: "".into(),
        };
        let sent = self
            .sink
            .lock()
            .await
            .send(Message::Close(Some(close)))
            .await;
        let reader = self
            .reader
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut reader) = reader else { return };
        if sent.is_err()
            || tokio::time::timeout(CLOSE_TIMEOUT, &mut reader)
                .await
                .is_err()
        {
            reader.abort();
        }
    }

    async fn send(&self, frame: String) -> Result<(), String> {
        let sent = self.sink.lock().await.send(Message::text(frame)).await;
        sent.map_err(|error| error.to_string())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let reader = self
            .reader
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(reader) = reader.take() {
            reader.abort();
        }
    }
}

/// buzzkit's words of a connection closed before its AUTH was accepted, of
/// the close's `code`.
fn closed_before_auth(code: Option<u16>) -> String {
    let code = code.map_or_else(|| "None".to_owned(), |code| code.to_string());
    format!("connection closed before NIP-42 auth completed (code {code})")
}

/// The connection's reader: buzzkit's `_read_loop`.
struct Reader {
    stream: SplitStream<Socket>,
    sink: Sink,
    shared: Shared,
    agent: Arc<Agent>,
}

impl Reader {
    async fn run(mut self) {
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
