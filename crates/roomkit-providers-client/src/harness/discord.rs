//! The replay of a Discord bot's cases: a room's send and a reaction,
//! replayed as every delivery provider's are (the harness's own `delivery`
//! module), and the gateway they run beside, served by a local fake of
//! Discord's gateway ([`GatewayFake`]).
//!
//! A case's request names its method (`method`) and holds its arguments:
//! for a send, the content of the event the room delivers, the channel and
//! the event's `thread_id`; for a reaction, the channel, the message and
//! the emoji. What Python gave is the method's return value as JSON, a
//! send's `ProviderResult` or a reaction's `null`.
//!
//! Every case runs on a source connected to the fake gateway, which made
//! known what the case's `gateway` says before the call. The fake serves
//! the frames of the fixture's `session` (HELLO, then on IDENTIFY, READY
//! and a `GUILD_CREATE` of each guild), acknowledges each heartbeat, keeps
//! what the client sent, and dispatches a frame on demand
//! ([`GatewayFake::dispatched`]). What a started source exchanges with it
//! is compared with Python's once ([`session_differences`]).
//!
//! The fixture is read as Python's discord.py wrote it, translated in two
//! places ([`read`]):
//!
//! - discord.py names itself in a request's `User-Agent`. The provider
//!   names its client, as every provider of the workspace does
//!   ([`USER_AGENT`](crate::USER_AGENT)): the recorded agent is left out,
//!   which the replay of a request reads as that rule.
//! - aiohttp's session bounds a whole request (`total`, 300 s) and a
//!   connection (`sock_connect`, 30 s). The client bounds a connection and
//!   each read of an answer: the recorded `total` is compared as the read
//!   timeout, `sock_connect` as the connect timeout. A REST answer is read
//!   at once, so a silent server ends either request at the same time.

use std::collections::BTreeSet;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use roomkit_ai::ProviderError;
use roomkit_core::model::{EventContent, InboundMessage, RoomEvent};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

use super::delivery::{self, Given, Kind};
pub use super::delivery::{MEASURES, RESULT};
use super::fake::Door;
use super::named::Named;
use super::self_test::Wrong;
use super::sms::webhook::message_form;
use super::{Case, Fixture, Replayed, Replays};

/// The call of every Discord case: the method its request names.
pub const DISCORD_CALL: &str = "discord_call";

/// What discord.py's `User-Agent` starts with.
const SDK_AGENT: &str = "DiscordBot (";

/// How long the fake waits on what a client is to send before it gives up:
/// far past any wait a case takes.
const PATIENCE: Duration = Duration::from_secs(30);

/// A future of what a provider's method gave, as JSON.
pub type Called<'a> = Pin<Box<dyn Future<Output = Result<Value, ProviderError>> + Send + 'a>>;

/// The fixture `text` writes, translated where the client differs from
/// aiohttp in how it is written (the module's documentation): the
/// recorded `User-Agent` of discord.py left out, and the timeouts named as
/// the client's.
#[must_use]
pub fn read(text: &str) -> Fixture {
    let mut fixture: Value = serde_json::from_str(text).unwrap();
    let cases = fixture["cases"].as_array_mut().unwrap();
    for exchange in cases.iter_mut().flat_map(|case| {
        let exchanges = case["exchanges"].as_array_mut();
        exchanges.into_iter().flatten()
    }) {
        let request = &mut exchange["request"];
        let headers = request["headers"].as_object_mut().unwrap();
        let agent = headers.get("user-agent").and_then(Value::as_str);
        if agent.is_some_and(|agent| agent.starts_with(SDK_AGENT)) {
            headers.remove("user-agent");
        }
        let timeouts = request["timeouts"].as_object_mut().unwrap();
        let total = timeouts.remove("total").unwrap();
        let connect = timeouts.remove("sock_connect").unwrap();
        assert!(timeouts.is_empty(), "a timeout no client has: {timeouts:?}");
        timeouts.insert("read".to_owned(), total);
        timeouts.insert("connect".to_owned(), connect);
    }
    serde_json::from_value(fixture).unwrap()
}

/// What a case asks of a Discord provider: the method and its arguments,
/// as Python's are named.
#[derive(Debug, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Asked {
    /// `send(event, to)`, the event an agent's message of `content` whose
    /// `channel_data.thread_id` is `thread_id`.
    Send {
        /// The content of the event the room delivers.
        content: Box<EventContent>,
        /// The channel, as handed: a number where the binding held one.
        to: Value,
        /// The message the event answers.
        thread_id: Option<String>,
    },
    /// `send_reaction(channel_id, message_id, emoji)`.
    SendReaction {
        /// The channel of the message.
        channel_id: String,
        /// The message.
        message_id: String,
        /// The emoji.
        emoji: String,
    },
}

impl Asked {
    /// The recipient of a send as the core hands it, a string: a number in
    /// its digits, as Python's `str` writes it.
    #[must_use]
    pub fn recipient(to: &Value) -> String {
        match to {
            Value::String(to) => to.clone(),
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_)) => other.to_string(),
        }
    }
}

/// The event a room delivers for a send's `content`, as the capture builds
/// it: an agent's message in `room-1`, whose `channel_data.thread_id` is
/// `thread_id` where one is given.
#[must_use]
pub fn event(content: EventContent, thread_id: Option<&str>) -> RoomEvent {
    let mut event = delivery::event_of(content);
    if let Some(thread_id) = thread_id {
        let thread_id = Value::from(thread_id);
        event.channel_data.insert("thread_id".to_owned(), thread_id);
    }
    event
}

/// A Discord provider the replay asks: each method of [`Asked`], what it
/// gave as JSON, an error standing for what Python's raised.
pub trait Discords {
    /// The member of the provider's configuration that holds its token,
    /// which its fixture names `<config key>` where a request carries it.
    const KEY: &'static str;

    /// What the provider gives for `asked`.
    fn asked<'a>(&'a self, asked: &'a Asked) -> Called<'a>;
}

/// The methods of a Discord provider, as the replay asks them.
struct DiscordCall;

impl<P: Discords + Sync> Kind<P> for DiscordCall {
    type Asked = Asked;

    const CALLS: &'static [&'static str] = &[DISCORD_CALL];

    fn key(case: &Case) -> String {
        let key = case.config.get(P::KEY).and_then(Value::as_str);
        key.unwrap_or_default().to_owned()
    }

    fn sent<'a>(provider: &'a P, asked: &'a Asked) -> Given<'a> {
        provider.asked(asked)
    }
}

/// Replays `case`, a case of `fixture` that calls a Discord provider.
pub async fn replay<P: Replays + Discords + Sync>(
    fixture: &Fixture,
    case: &Case,
    door: &Door,
) -> Replayed {
    delivery::replay::<P, DiscordCall>(fixture, case, door).await
}

/// Replays every case of `fixture`, a Discord provider's: how many
/// replayed as Python, and how many are among `named` and differ and do as
/// their entry states. Fails for a case that is neither, and for a named
/// case that replays as Python.
pub async fn replayed_or_named<P: Replays + Discords + Sync>(
    fixture: &Fixture,
    named: &Named,
) -> (usize, usize) {
    delivery::replayed_or_named::<P, DiscordCall>(fixture, named).await
}

/// Replays the case `name` of `fixture`, requires that it is as Python,
/// then requires the replay to refuse each of `wrongs`: the self-test of
/// what a Discord replay compares.
pub async fn refuses<P: Replays + Discords + Sync>(
    fixture: &Fixture,
    name: &str,
    wrongs: &[Wrong],
) {
    delivery::refuses::<P, DiscordCall>(fixture, name, wrongs).await;
}

/// A nonce that is not one Python draws: the replay compares a message's
/// body around its nonce, which must be the digits of a number of 64 bits.
/// For a case whose first request sends a message.
pub const NONCE: [Wrong; 2] = [
    ("a nonce of letters", "its body", |r| {
        let body = String::from_utf8(r.seen[0].body.clone()).unwrap();
        let mut body: Value = serde_json::from_str(&body).unwrap();
        body["nonce"] = Value::from("nonce");
        r.seen[0].body = body.to_string().into_bytes();
    }),
    ("a nonce past 64 bits", "its body", |r| {
        let body = String::from_utf8(r.seen[0].body.clone()).unwrap();
        let mut body: Value = serde_json::from_str(&body).unwrap();
        body["nonce"] = Value::from("18446744073709551616");
        r.seen[0].body = body.to_string().into_bytes();
    }),
];

/// A message sent again with a nonce drawn anew, which Discord would not
/// know for the same message (`enforce_nonce`): every request of a message
/// carries the nonce of its first. For a case whose second request sends a
/// message again, as JSON.
pub const NONCE_SENT_AGAIN: [Wrong; 1] = [("a nonce drawn anew", "request 1: its body", |r| {
    let body = String::from_utf8(r.seen[1].body.clone()).unwrap();
    let mut body: Value = serde_json::from_str(&body).unwrap();
    let drawn = body["nonce"].as_str().unwrap().parse::<u64>().unwrap();
    body["nonce"] = Value::from(drawn.wrapping_add(1).to_string());
    r.seen[1].body = body.to_string().into_bytes();
})];

/// A message sent after one Discord took, with the nonce of that one,
/// which Discord answers with the message it took (`enforce_nonce`): the
/// next message is not sent. For a case whose second request sends the
/// next message, as JSON.
pub const NONCE_OF_THE_MESSAGE_TAKEN: [Wrong; 1] = [(
    "the nonce of the message taken",
    "request 1: its body",
    |r| {
        let first = String::from_utf8(r.seen[0].body.clone()).unwrap();
        let first: Value = serde_json::from_str(&first).unwrap();
        let body = String::from_utf8(r.seen[1].body.clone()).unwrap();
        let mut body: Value = serde_json::from_str(&body).unwrap();
        body["nonce"] = first["nonce"].clone();
        r.seen[1].body = body.to_string().into_bytes();
    },
)];

/// A wait read from the answer's body (Discord's `retry_after`) taken
/// short: it is compared exactly, as one read from the headers. For a case
/// whose first wait is one.
pub const BODY_WAIT: [Wrong; 1] = [("a retry_after taken short", "a wait of", |r| {
    r.waits[0] *= 0.9;
})];

/// What a started source and the gateway exchange before any case, as the
/// fixture's `session` writes Python's.
#[derive(Clone, Debug, Deserialize)]
pub struct Session {
    /// The REST exchanges of discord.py's login, before it connects.
    login: Vec<Value>,
    /// The URL discord.py connects to.
    url: String,
    /// The IDENTIFY it sends.
    identify: Value,
    /// Every frame the fake gateway sent: HELLO, READY, then a
    /// `GUILD_CREATE` of each guild.
    frames: Vec<Value>,
    /// The close discord.py sent as RoomKit's source stopped.
    stop_close: Close,
}

/// A close a client sent: its code and its reason.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Close {
    /// Its code: 1005 for a close that names none.
    pub code: u16,
    /// Its reason, `""` for none.
    pub reason: String,
}

impl Session {
    /// The session of the fixture `text` writes.
    #[must_use]
    pub fn of(text: &str) -> Self {
        let fixture: Value = serde_json::from_str(text).unwrap();
        serde_json::from_value(fixture["session"].clone()).unwrap()
    }

    /// The frame of the event `event`, the first one.
    fn frame(&self, event: &str) -> &Value {
        let found = self.frames.iter().find(|frame| frame["t"] == event);
        found.unwrap_or_else(|| panic!("the session sends no {event}"))
    }

    /// HELLO, the first frame.
    fn hello(&self) -> &Value {
        let hello = &self.frames[0];
        assert_eq!(hello["op"], 10, "the session starts with HELLO");
        hello
    }

    /// The `GUILD_CREATE` of `guild`, a guild a case's gateway names: of
    /// its id, in the form the case makes it known, its channels those the
    /// case names, in order. The cases may make one guild known in more
    /// than one form.
    fn guild(&self, guild: &Value) -> &Value {
        let id = &guild["id"];
        let channels = |listed: &Value| -> Vec<Value> {
            let listed = listed.as_array().into_iter().flatten();
            listed.map(|channel| channel["id"].clone()).collect()
        };
        let named = channels(&guild["channels"]);
        let mut found = self.frames.iter().filter(|frame| {
            frame["t"] == "GUILD_CREATE"
                && frame["d"]["id"] == *id
                && channels(&frame["d"]["channels"]) == named
        });
        found.next().unwrap_or_else(|| {
            panic!(
                "the session sends no GUILD_CREATE of the guild {id} with the channels {named:?}"
            )
        })
    }
}

/// What a client sent the fake gateway.
#[derive(Clone, Debug, Default)]
pub struct GatewaySeen {
    /// The target of each connection's upgrade request: its path and its
    /// query.
    pub targets: Vec<String>,
    /// Each IDENTIFY, as sent.
    pub identifies: Vec<Value>,
    /// Each RESUME, as sent.
    pub resumes: Vec<Value>,
    /// Each close, as sent.
    pub closes: Vec<Close>,
    /// When the fake sent the last `GUILD_CREATE` of the session, on the
    /// runtime's clock: a test that moves it on moves this time on too.
    pub guilds_sent: Option<Instant>,
}

/// What the fake serves each connection: the session's frames a case's
/// gateway names.
struct Script {
    hello: Value,
    /// READY and the `GUILD_CREATE` of each guild, for a gateway that is
    /// ready; none for one that sends no READY.
    ready: Vec<Value>,
}

impl Script {
    /// The frames of `session` the case's `gateway` names: whether it gets
    /// ready, and its guilds, each of which READY must name.
    fn of(session: &Session, gateway: &Value) -> Self {
        let hello = session.hello().clone();
        if gateway["ready"] != true {
            return Self {
                hello,
                ready: Vec::new(),
            };
        }
        let ready = session.frame("READY").clone();
        let in_ready: BTreeSet<&str> = ready["d"]["guilds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|guild| guild["id"].as_str().unwrap())
            .collect();
        let guilds = gateway["guilds"].as_array().unwrap();
        let named: BTreeSet<&str> = guilds
            .iter()
            .map(|guild| guild["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            in_ready, named,
            "the session's READY names the case's guilds"
        );
        let mut frames = vec![ready];
        frames.extend(guilds.iter().map(|guild| session.guild(guild).clone()));
        Self {
            hello,
            ready: frames,
        }
    }
}

/// A local fake of Discord's gateway, serving the frames of a fixture's
/// session to each connection, over plain WebSocket. It echoes a close at
/// once, once a test lets it through ([`hold_echoes`](Self::hold_echoes)),
/// or never, the connection dropped ([`drop_on_close`](Self::drop_on_close)).
/// It stops when it is dropped.
#[derive(Debug)]
pub struct GatewayFake {
    address: SocketAddr,
    seen: Arc<Mutex<GatewaySeen>>,
    /// How many IDENTIFY were taken.
    identified: watch::Receiver<usize>,
    /// The highest sequence a heartbeat of the client named.
    beaten: watch::Receiver<u64>,
    /// How many closes were taken.
    closed: watch::Receiver<usize>,
    /// How many dispatches were written.
    writes: watch::Receiver<usize>,
    echoes: Echoes,
    /// Whether the heartbeats are left unacknowledged.
    acks_held: Arc<AtomicBool>,
    dispatches: mpsc::UnboundedSender<Value>,
    server: JoinHandle<()>,
}

/// The echo of a client's close: sent at once, held until a test lets it
/// through, the socket sending it on its next read, or never sent, the
/// connection dropped.
#[derive(Clone, Debug, Default)]
struct Echoes {
    held: Arc<AtomicBool>,
    let_through: Arc<Notify>,
    dropped: Arc<AtomicBool>,
}

impl GatewayFake {
    /// A fake on a fresh loopback port, serving `session`'s frames as the
    /// case's `gateway` names them: HELLO, then on IDENTIFY, where it is
    /// ready, READY and a `GUILD_CREATE` of each of its guilds. READY's
    /// `resume_gateway_url` names the fake, so that a resume stays on the
    /// machine. Called within a runtime, where a provider is built.
    #[must_use]
    pub fn serving(session: &Session, gateway: &Value) -> Self {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let listener = TcpListener::from_std(listener).unwrap();
        let address = listener.local_addr().unwrap();
        let mut script = Script::of(session, gateway);
        if let Some(ready) = script.ready.first_mut() {
            ready["d"]["resume_gateway_url"] = Value::from(format!("ws://{address}"));
        }
        let seen = Arc::new(Mutex::new(GatewaySeen::default()));
        let (identify, identified) = watch::channel(0);
        let (beat, beaten) = watch::channel(0);
        let (close, closed) = watch::channel(0);
        let (write, writes) = watch::channel(0);
        let echoes = Echoes::default();
        let acks_held = Arc::new(AtomicBool::new(false));
        let (dispatches, to_dispatch) = mpsc::unbounded_channel();
        let serving = Serving {
            script: Arc::new(script),
            seen: Arc::clone(&seen),
            identify: Arc::new(identify),
            beat: Arc::new(beat),
            close: Arc::new(close),
            write: Arc::new(write),
            echoes: echoes.clone(),
            acks_held: Arc::clone(&acks_held),
            dispatched: Arc::new(tokio::sync::Mutex::new(to_dispatch)),
        };
        let server = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(serving.clone().connection(socket));
            }
        });
        Self {
            address,
            seen,
            identified,
            beaten,
            closed,
            writes,
            echoes,
            acks_held,
            dispatches,
            server,
        }
    }

    /// The URL a gateway connects to it at: `ws://` and its address.
    #[must_use]
    pub fn url(&self) -> String {
        format!("ws://{}", self.address)
    }

    /// What the clients sent so far.
    #[must_use]
    pub fn seen(&self) -> GatewaySeen {
        self.seen.lock().unwrap().clone()
    }

    /// Returns once an IDENTIFY was taken, and answered.
    pub async fn identified(&self) {
        let mut identified = self.identified.clone();
        let taken = identified.wait_for(|taken| *taken > 0);
        tokio::time::timeout(PATIENCE, taken)
            .await
            .expect("the client identifies")
            .unwrap();
    }

    /// Leaves each heartbeat a client sends from now on unacknowledged: a
    /// [`dispatched`](Self::dispatched) then leaves no frame of the fake in
    /// flight, its acknowledgement unsent.
    pub fn hold_acks(&self) {
        self.acks_held.store(true, Ordering::SeqCst);
    }

    /// Holds the echo of each close a client sends from now on, until
    /// [`echo`](Self::echo) lets it through.
    pub fn hold_echoes(&self) {
        self.echoes.held.store(true, Ordering::SeqCst);
    }

    /// Drops each connection whose client sends a close from now on, the
    /// close never echoed: a connection Discord ends with no answer.
    pub fn drop_on_close(&self) {
        self.echoes.dropped.store(true, Ordering::SeqCst);
    }

    /// Lets the echo of one close held through.
    pub fn echo(&self) {
        self.echoes.let_through.notify_one();
    }

    /// Returns once a client sent a close.
    pub async fn closed(&self) {
        let mut closed = self.closed.clone();
        let taken = closed.wait_for(|taken| *taken > 0);
        tokio::time::timeout(PATIENCE, taken)
            .await
            .expect("the client closes")
            .unwrap();
    }

    /// Sends `frame`, a dispatch, as [`dispatched`](Self::dispatched) does,
    /// on the connection that takes the dispatches, the next one where none
    /// does; returns once it was written, read or not.
    pub async fn written(&self, frame: Value) {
        let before = *self.writes.borrow();
        self.dispatches.send(frame).unwrap();
        let mut writes = self.writes.clone();
        let written = writes.wait_for(|writes| *writes > before);
        tokio::time::timeout(PATIENCE, written)
            .await
            .expect("the fake writes the dispatch")
            .unwrap();
    }

    /// Sends `frame`, a dispatch, then asks the client for a heartbeat, and
    /// returns once one names the frame's sequence: the client read the
    /// frame, and everything before it.
    pub async fn dispatched(&self, frame: Value) {
        let sequence = frame["s"].as_u64().expect("a dispatch has a sequence");
        self.dispatches.send(frame).unwrap();
        let mut beaten = self.beaten.clone();
        let read = beaten.wait_for(|beaten| *beaten >= sequence);
        tokio::time::timeout(PATIENCE, read)
            .await
            .expect("the client reads the dispatch")
            .unwrap();
    }
}

impl Drop for GatewayFake {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// What every connection of a fake shares.
#[derive(Clone)]
struct Serving {
    script: Arc<Script>,
    seen: Arc<Mutex<GatewaySeen>>,
    identify: Arc<watch::Sender<usize>>,
    beat: Arc<watch::Sender<u64>>,
    close: Arc<watch::Sender<usize>>,
    write: Arc<watch::Sender<usize>>,
    echoes: Echoes,
    acks_held: Arc<AtomicBool>,
    /// The dispatches to send, taken by one connection at a time.
    dispatched: Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<Value>>>,
}

/// One connection's socket.
type Socket = tokio_tungstenite::WebSocketStream<TcpStream>;

impl Serving {
    /// Serves one connection to its end.
    async fn connection(self, socket: TcpStream) {
        let target = Arc::new(Mutex::new(String::new()));
        let kept = Arc::clone(&target);
        #[expect(
            clippy::result_large_err,
            reason = "the callback's error is tungstenite's response, as its type is"
        )]
        let callback = move |request: &Request, response: Response| {
            *kept.lock().unwrap() = request.uri().to_string();
            Ok(response)
        };
        let Ok(mut socket) = accept_hdr_async(socket, callback).await else {
            return;
        };
        let target = target.lock().unwrap().clone();
        self.seen.lock().unwrap().targets.push(target);
        let mut last = 0;
        send(&mut socket, &self.script.hello).await;
        let mut dispatched = self.dispatched.lock().await;
        loop {
            tokio::select! {
                received = socket.next() => {
                    let Some(Ok(message)) = received else { break };
                    if let Message::Close(frame) = &message {
                        let close = frame.as_ref().map_or_else(
                            || Close {
                                code: 1005,
                                reason: String::new(),
                            },
                            |frame| Close {
                                code: u16::from(frame.code),
                                reason: frame.reason.to_string(),
                            },
                        );
                        if self.closed(close).await {
                            continue;
                        }
                        break;
                    }
                    let Message::Text(text) = message else { continue };
                    let Ok(sent) = serde_json::from_str::<Value>(text.as_str()) else {
                        continue;
                    };
                    self.answered(&mut socket, sent, &mut last).await;
                }
                frame = dispatched.recv() => {
                    let Some(frame) = frame else { break };
                    last = last.max(frame["s"].as_u64().unwrap_or_default());
                    send(&mut socket, &frame).await;
                    send(&mut socket, &json!({"op": 1, "d": null})).await;
                    self.write.send_modify(|written| *written += 1);
                }
            }
        }
    }

    /// Takes a close the client sent, of `code`: kept, then, where echoes
    /// are held, waits until the test lets its echo through. Whether the
    /// connection is served on, to send the echo: not where closes drop it.
    async fn closed(&self, close: Close) -> bool {
        self.seen.lock().unwrap().closes.push(close);
        self.close.send_modify(|taken| *taken += 1);
        if self.echoes.dropped.load(Ordering::SeqCst) {
            return false;
        }
        if self.echoes.held.load(Ordering::SeqCst) {
            self.echoes.let_through.notified().await;
        }
        true
    }

    /// Answers `sent`, what the client sent: IDENTIFY with the session's
    /// frames, a heartbeat with its acknowledgement, RESUME with RESUMED.
    /// `last` is the last sequence sent.
    async fn answered(&self, socket: &mut Socket, sent: Value, last: &mut u64) {
        match sent["op"].as_u64() {
            Some(2) => {
                self.seen.lock().unwrap().identifies.push(sent);
                // READY and the guilds in one write, as Discord's arrive at
                // once: the client reads them all before any wait of its own.
                for frame in &self.script.ready {
                    *last = (*last).max(frame["s"].as_u64().unwrap_or_default());
                    socket.feed(Message::text(frame.to_string())).await.ok();
                }
                socket.flush().await.ok();
                if self.script.ready.len() > 1 {
                    self.seen.lock().unwrap().guilds_sent = Some(Instant::now());
                }
                self.identify.send_modify(|taken| *taken += 1);
            }
            Some(1) => {
                if !self.acks_held.load(Ordering::SeqCst) {
                    send(socket, &json!({"op": 11})).await;
                }
                let named = sent["d"].as_u64().unwrap_or_default();
                self.beat
                    .send_modify(|beaten| *beaten = (*beaten).max(named));
            }
            Some(6) => {
                self.seen.lock().unwrap().resumes.push(sent);
                let resumed = json!({"op": 0, "s": *last, "t": "RESUMED", "d": {}});
                send(socket, &resumed).await;
            }
            _ => {}
        }
    }
}

/// Sends `frame` as a text message.
async fn send(socket: &mut Socket, frame: &Value) {
    socket.send(Message::text(frame.to_string())).await.ok();
}

/// Every way what a started source and the fake gateway exchanged differs
/// from what Python's did, as the fixture's `session` writes it: the
/// gateway URL, each member of the IDENTIFY (its token named `<config
/// key>`, `key`, and its `properties.os` the platform's name, whatever it
/// is) and those Python's does not send, the login discord.py sends over
/// REST first, the moment it is ready, `ready`, against when the fake sent
/// the last `GUILD_CREATE`, both on the runtime's clock, and the close the
/// source's stop sent: called once it stopped.
#[must_use]
pub fn session_differences(
    session: &Session,
    seen: &GatewaySeen,
    key: &str,
    ready: Instant,
) -> Vec<String> {
    let mut found = Vec::new();
    let url = reqwest::Url::parse(&session.url).unwrap();
    let target = &url[url::Position::BeforePath..url::Position::AfterQuery];
    match seen.targets.as_slice() {
        [given] if given == target => {}
        [given] => found.push(format!(
            "the gateway URL is {given}, where Python's is {target}"
        )),
        given => found.push(format!("{} connections, where Python made 1", given.len())),
    }
    match seen.identifies.as_slice() {
        [given] => identify_differs(&session.identify, given, key, &mut found),
        given => found.push(format!("{} IDENTIFY, where Python sent 1", given.len())),
    }
    if !session.login.is_empty() {
        let asked: Vec<String> = session
            .login
            .iter()
            .map(|exchange| {
                let request = &exchange["request"];
                let path = reqwest::Url::parse(request["url"].as_str().unwrap()).unwrap();
                format!("{} {}", request["method"].as_str().unwrap(), path.path())
            })
            .collect();
        found.push(format!(
            "the login: no request, where discord.py sends {}",
            asked.join(", ")
        ));
    }
    if let Some(sent) = seen.guilds_sent
        && ready.saturating_duration_since(sent) < Duration::from_secs(2)
    {
        found.push(
            "ready less than 2 s after the last GUILD_CREATE, where discord.py waits 2 s past it"
                .to_owned(),
        );
    }
    let stop = &session.stop_close;
    match seen.closes.as_slice() {
        [given] if given == stop => {}
        given => found.push(format!(
            "the stop's closes are {}, where Python's is {}",
            closes_written(given),
            closes_written(std::slice::from_ref(stop)),
        )),
    }
    found
}

/// `closes`, each its code and its reason.
fn closes_written(closes: &[Close]) -> String {
    let written: Vec<String> = closes
        .iter()
        .map(|close| format!("{} {:?}", close.code, close.reason))
        .collect();
    format!("[{}]", written.join(", "))
}

/// Where `given`, the IDENTIFY the client sent, differs from `expected`,
/// Python's: member by member of its payload, the token and the platform
/// written as the fixture writes them.
fn identify_differs(expected: &Value, given: &Value, key: &str, found: &mut Vec<String>) {
    if given["op"] != expected["op"] {
        found.push(format!("the IDENTIFY's op is {}", given["op"]));
    }
    let mut given = given["d"].clone();
    let expected = expected["d"].as_object().unwrap();
    let written = |token: &str| token.replace(key, "<config key>");
    if let Some(Value::String(token)) = given.get_mut("token") {
        *token = written(token);
    }
    if let Some(Value::String(os)) = given.pointer_mut("/properties/os")
        && !os.is_empty()
    {
        "<sys.platform>".clone_into(os);
    }
    let given = given.as_object().unwrap();
    for (name, expected) in expected {
        match given.get(name) {
            Some(given) if given == expected => {}
            Some(given) => found.push(format!(
                "the IDENTIFY's {name} is {given}, where Python's is {expected}"
            )),
            None => found.push(format!(
                "the IDENTIFY has no {name}, where Python's is {expected}"
            )),
        }
    }
    let more: Vec<String> = given
        .iter()
        .filter(|(name, _)| !expected.contains_key(*name))
        .map(|(name, given)| format!("{name} {given}"))
        .collect();
    if !more.is_empty() {
        found.push(format!(
            "the IDENTIFY sends {}, which Python's does not",
            more.join(", ")
        ));
    }
}

/// A difference of the session a provider names: the difference, whole,
/// and why the provider differs so.
pub type SessionEntry = (&'static str, &'static str);

/// Fails unless `found`, the session's differences, are those `named`
/// states, each the whole of its entry's words, in order, and none other;
/// and unless each entry says why.
pub fn held_to(found: &[String], named: &[SessionEntry]) {
    for (_, reason) in named {
        assert!(reason.ends_with('.'), "{reason}");
    }
    let as_named = found.len() == named.len()
        && found
            .iter()
            .zip(named)
            .all(|(found, (stated, _))| found == stated);
    let stated: Vec<&str> = named.iter().map(|(stated, _)| *stated).collect();
    assert!(
        as_named,
        "the session differs from Python's otherwise than named, {stated:?}: {found:#?}"
    );
}

/// What the source handed on of a dispatch, in the fixture's form:
/// `emitted`, each message as Python's `model_dump(mode="json")` writes
/// it, and `events`, each reaction as the dict Python's `on_event` gets.
#[must_use]
pub fn dispatched(messages: &[InboundMessage], events: &[Value]) -> Value {
    let emitted: Vec<Value> = messages.iter().map(message_form).collect();
    json!({ "emitted": emitted, "events": events })
}

#[cfg(test)]
mod tests {
    use super::held_to;

    // A difference named by its start only is not held: whatever follows
    // it, an IDENTIFY member or a value, would pass unread.
    #[test]
    #[should_panic(expected = "otherwise than named")]
    fn a_difference_named_by_its_start_only_is_not_held() {
        let found = [
            "the IDENTIFY's token is \"Bot <config key>\", where Python's is \"<config \
                      key>\""
                .to_owned(),
        ];
        held_to(&found, &[("the IDENTIFY's token is", "A reason.")]);
    }
}
