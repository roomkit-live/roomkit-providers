//! One connection to the relay's WebSocket: buzzkit's `connect`,
//! `publish`, `subscribe` and `close`. Its reader ([`super::reader`])
//! answers the NIP-42 challenge, hands each OK to the publication it
//! answers, and each event of the subscription on.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::stream::SplitSink;
use futures_util::{SinkExt as _, StreamExt as _};
use nostr::{Event, JsonUtil as _};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::error::ProtocolError;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Error, Message};

use super::closed::{Close, Closes};
use super::pace::{ANSWER_TIMEOUT, Awaited, Pace};
use super::reach::Reach;
use super::reader::Reader;
use super::socket::{Socket, dial};
use crate::agent::Agent;

/// The one subscription buzzkit makes: its id.
pub(super) const SUBSCRIPTION: &str = "sub";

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

pub(super) type Sink = Arc<tokio::sync::Mutex<SplitSink<Socket, Message>>>;

/// What the reader and the connection share.
#[derive(Default)]
pub(super) struct Wire {
    /// The id of the AUTH sent, which an OK answers.
    pub(super) auth_id: Option<String>,
    /// The connection's wait for the AUTH's answer, settled once.
    pub(super) auth: Option<oneshot::Sender<Result<(), String>>>,
    /// The publications that wait for their OK, by event id.
    pub(super) pending: HashMap<String, oneshot::Sender<Answer>>,
    /// The subscription, once asked.
    pub(super) subscribed: Option<mpsc::UnboundedSender<Item>>,
    /// The code of the close that ended the connection: the relay's, or the
    /// client's, where one ended it.
    pub(super) close_code: Option<u16>,
    /// The close frames received and sent, for the words of a send on the
    /// connection once it is closed.
    pub(super) closes: Closes,
}

pub(super) type Shared = Arc<Mutex<Wire>>;

pub(super) fn wire(shared: &Shared) -> std::sync::MutexGuard<'_, Wire> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The reader's answer to the agent's AUTH, which a connection opened
/// waits for.
pub(crate) type Authenticating = oneshot::Receiver<Result<(), String>>;

/// A connection to the relay: opened, then authenticated.
pub(crate) struct Connection {
    sink: Sink,
    shared: Shared,
    reader: Mutex<Option<JoinHandle<()>>>,
    items: tokio::sync::Mutex<mpsc::UnboundedReceiver<Item>>,
    items_sender: mpsc::UnboundedSender<Item>,
}

impl Connection {
    /// Opens the relay's WebSocket as `agent`, its reader started to answer
    /// the relay's challenge: buzzkit's `connect`, up to its wait for the
    /// AUTH's answer ([`authenticated`](Self::authenticated)).
    ///
    /// # Errors
    ///
    /// The words of what websockets raises: the WebSocket not opened.
    pub(crate) async fn open(
        agent: &Arc<Agent>,
        reach: &Reach,
    ) -> Result<(Arc<Self>, Authenticating), Unmade> {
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
        let reader = Reader::new(
            stream,
            Arc::clone(&sink),
            Arc::clone(&shared),
            Arc::clone(agent),
        );
        let (items_sender, items) = mpsc::unbounded_channel();
        let connection = Arc::new(Self {
            sink,
            shared,
            reader: Mutex::new(Some(tokio::spawn(reader.run()))),
            items: tokio::sync::Mutex::new(items),
            items_sender,
        });
        Ok((connection, auth))
    }

    /// Waits for the relay to accept the agent's AUTH (`auth`, which
    /// [`open`](Self::open) gave), and closes the connection where it does
    /// not: the rest of buzzkit's `connect`.
    ///
    /// # Errors
    ///
    /// The words of what buzzkit raises: the AUTH refused (`NIP-42 auth
    /// rejected: <reason>`), the connection closed before it was accepted,
    /// a frame its reader fails on, no answer in time (`TimeoutError`).
    pub(crate) async fn authenticated(
        &self,
        auth: Authenticating,
        pace: &Pace,
    ) -> Result<(), Unmade> {
        let authenticated = tokio::select! {
            settled = auth => settled.unwrap_or_else(|_| Err(self.closed_before_auth())),
            () = (pace.unanswered)(Awaited::Auth, ANSWER_TIMEOUT) => Err(TIMED_OUT.to_owned()),
        };
        let Err(words) = authenticated else {
            return Ok(());
        };
        let close_code = self.close_code();
        self.close().await;
        Err(Unmade { words, close_code })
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
            answer = answer => answer.map_err(|_| closed_before_answer(self.close_code())),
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
        if sent.is_ok() {
            wire(&self.shared).closes.sent(Close::new(1000, ""));
        }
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

    /// Sends `frame`.
    ///
    /// # Errors
    ///
    /// The words of the failure: websockets' where the connection is
    /// closed, which a connection that ended says before it writes.
    async fn send(&self, frame: String) -> Result<(), String> {
        let refused = wire(&self.shared).closes.refused();
        if let Some(words) = refused {
            return Err(words);
        }
        let sent = self.sink.lock().await.send(Message::text(frame)).await;
        sent.map_err(|error| {
            let closed = matches!(
                error,
                Error::AlreadyClosed
                    | Error::ConnectionClosed
                    | Error::Protocol(ProtocolError::SendAfterClosing)
            );
            if closed {
                wire(&self.shared).closes.words()
            } else {
                error.to_string()
            }
        })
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
pub(super) fn closed_before_auth(code: Option<u16>) -> String {
    format!(
        "connection closed before NIP-42 auth completed (code {})",
        code_of(code)
    )
}

/// buzzkit's words of a connection closed before the relay answered a
/// publication, of the close's `code`: what Python's source logs of a join
/// or a presence it failed.
fn closed_before_answer(code: Option<u16>) -> String {
    format!(
        "connection closed before the relay answered (code {})",
        code_of(code)
    )
}

/// A close's code as Python writes it: `None` where there was none.
fn code_of(code: Option<u16>) -> String {
    code.map_or_else(|| "None".to_owned(), |code| code.to_string())
}
