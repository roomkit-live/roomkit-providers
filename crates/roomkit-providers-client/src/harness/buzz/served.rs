//! One connection the fake relay serves: the upgrade, answered as the
//! attempt says, then the exchange of frames, each recorded.

use std::sync::{Arc, Mutex};

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt as _;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::LOCATION;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use super::reach::Ports;
use super::relay::{Io, SUBSCRIPTION};
use super::session::{Handled, Script, Unanswered};

/// One connection served: the `number`-th the fake took, as `attempt`
/// says, the case's `last` or not.
pub(super) struct Served<'a> {
    pub(super) attempt: &'a Value,
    pub(super) number: usize,
    pub(super) last: bool,
    pub(super) ports: &'a Ports,
    pub(super) script: &'a Script,
    pub(super) handled: &'a Handled,
    pub(super) presence: bool,
    pub(super) frames: Vec<Value>,
    /// How many events were sent on the subscription.
    pub(super) sent_events: usize,
    /// The id of the client's AUTH.
    pub(super) auth_id: String,
}

type Socket = WebSocketStream<Box<dyn Io>>;

/// The status and the location an attempt answers the upgrade with in
/// place of its acceptance: a redirect, or a refusal.
type Answer = (u16, Option<String>);

/// The answer of `attempt` in place of the upgrade's acceptance, if it
/// answers one.
fn answer_of(attempt: &Value) -> Option<Answer> {
    let (status, location) = match attempt.get("redirect") {
        Some(redirect) => (&redirect["status"], &redirect["location"]),
        None => (attempt.get("upgrade_refused")?, &attempt["location"]),
    };
    let status = u16::try_from(status.as_u64()?).ok()?;
    Some((status, location.as_str().map(str::to_owned)))
}

/// What a connection asked in its upgrade: its `Host`, its path and query,
/// its `Authorization` where it sent one, and the extensions it offered
/// (`Sec-WebSocket-Extensions`) where it offered any, none of which the
/// fake agrees to.
#[derive(Clone, Default)]
struct Asked {
    host: String,
    path: String,
    authorization: Option<String>,
    extensions: Option<String>,
}

impl Asked {
    /// The connection as the fixture records it, with its `frames`.
    fn recorded(self, frames: Vec<Value>) -> Value {
        let mut recorded = json!({"host": self.host, "path": self.path});
        recorded["frames"] = Value::Array(frames);
        if let Some(authorization) = self.authorization {
            recorded["authorization"] = Value::from(authorization);
        }
        if let Some(extensions) = self.extensions {
            recorded["extensions"] = Value::from(extensions);
        }
        recorded
    }
}

/// The upgrade the source asks on `stream`: what it asked, and the socket
/// where no `answer` takes the acceptance's place.
async fn upgraded(
    stream: Box<dyn Io>,
    answer: Option<Answer>,
    ports: &Ports,
) -> (Asked, Option<Socket>) {
    let asked = Arc::new(Mutex::new(Asked::default()));
    let seen = Arc::clone(&asked);
    let status = answer.as_ref().map(|(status, _)| *status);
    let located = answer.and_then(|(_, location)| location);
    let located = located.map(|location| ports.placed(&location));
    #[expect(
        clippy::result_large_err,
        reason = "tungstenite's callback refuses an upgrade with its response"
    )]
    let upgrade = move |request: &Request, response: Response| {
        let header = |name: &str| {
            let value = request.headers().get(name).map(HeaderValue::to_str);
            value.and_then(Result::ok).map(str::to_owned)
        };
        let path = request.uri().path_and_query().map(ToString::to_string);
        *seen.lock().unwrap() = Asked {
            host: header("host").unwrap_or_default(),
            path: path.unwrap_or_default(),
            authorization: header("authorization"),
            extensions: header("sec-websocket-extensions"),
        };
        let Some(status) = status else {
            return Ok(response);
        };
        let mut refusal = ErrorResponse::new(None);
        *refusal.status_mut() = status.try_into().unwrap();
        if let Some(location) = &located {
            let location = HeaderValue::from_str(location).unwrap();
            refusal.headers_mut().insert(LOCATION, location);
        }
        Err(refusal)
    };
    let accepted = tokio_tungstenite::accept_hdr_async(stream, upgrade).await;
    let asked = asked.lock().unwrap().clone();
    (asked, accepted.ok())
}

/// What the fixture records of an upgrade answered otherwise than
/// accepted.
fn answered_frame(answer: Option<Answer>) -> Value {
    match answer {
        Some((status, Some(location))) => json!({
            "relay answers the upgrade": {"status": status, "location": location},
        }),
        Some((status, None)) => json!({ "relay refuses the upgrade": status }),
        None => json!({ "relay refuses the upgrade": Value::Null }),
    }
}

impl Served<'_> {
    pub(super) async fn run(mut self, stream: Box<dyn Io>) -> Value {
        let answer = answer_of(self.attempt);
        let (asked, socket) = upgraded(stream, answer.clone(), self.ports).await;
        let Some(mut socket) = socket else {
            self.frames.push(answered_frame(answer));
            return asked.recorded(self.frames);
        };
        let beats = self.attempt["beats"].as_u64().unwrap_or(0);
        self.script.update(|state| {
            state.beats = usize::try_from(beats).unwrap();
            state.heartbeat_parked = false;
        });
        if let Some(raw) = self.attempt.get("at_challenge") {
            self.send_raw(&mut socket, &raw.clone()).await;
        } else if self.attempt["challenge"] == false {
            self.script.not_answering(Unanswered::Auth);
        } else {
            let challenge = format!("roomkit-capture-challenge-{}", self.number);
            self.send(&mut socket, json!(["AUTH", challenge])).await;
        }
        self.exchange(&mut socket).await;
        asked.recorded(self.frames)
    }

    async fn send(&mut self, socket: &mut Socket, frame: Value) {
        self.frames.push(json!({ "relay": frame }));
        drop(socket.send(Message::text(frame.to_string())).await);
    }

    /// Sends the frame `raw` writes as it is written, whatever it reads as:
    /// its `text`, or a NOTICE of its `size` in bytes.
    async fn send_raw(&mut self, socket: &mut Socket, raw: &Value) {
        self.frames.push(json!({ "relay sends": raw }));
        let text = match raw["size"].as_u64() {
            Some(size) => notice_of(usize::try_from(size).unwrap()),
            None => raw["text"].as_str().unwrap().to_owned(),
        };
        drop(socket.send(Message::text(text)).await);
    }

    /// Sends `frame`, recorded as `recorded`.
    async fn send_as(&mut self, socket: &mut Socket, frame: Value, recorded: Value) {
        self.frames.push(json!({ "relay": recorded }));
        drop(socket.send(Message::text(frame.to_string())).await);
    }

    /// Reads the client's frames and answers them, and plays the session's
    /// script once it is settled, until the connection ends.
    async fn exchange(&mut self, socket: &mut Socket) {
        let mut subscribed = false;
        let mut live = self.attempt["live"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter();
        let mut ended = false;
        loop {
            let step = settled(
                self.script.clone(),
                Arc::clone(self.handled),
                self.sent_events,
                self.presence,
                subscribed && !ended,
            );
            tokio::select! {
                received = socket.next() => {
                    let Some(Ok(message)) = received else { return };
                    match self.received(socket, message).await {
                        Some(asked) => subscribed |= asked,
                        None => return,
                    }
                }
                () = step => {
                    // A raw frame goes out with the event after it, which
                    // the source handles, unless it left the connection.
                    let mut item = live.next();
                    while let Some(raw) = item.as_ref().and_then(|item| item.get("raw")) {
                        self.send_raw(socket, &raw.clone()).await;
                        item = live.next();
                    }
                    if let Some(event) = item {
                        self.sent_events += 1;
                        self.send(socket, json!(["EVENT", SUBSCRIPTION, event])).await;
                    } else {
                        ended = true;
                        if self.end(socket).await {
                            return;
                        }
                    }
                }
            }
        }
    }

    /// What the client sent, recorded and answered: whether it
    /// subscribed; `None` once it closed, the close's echo sent, or once
    /// the answer reset the connection.
    async fn received(&mut self, socket: &mut Socket, message: Message) -> Option<bool> {
        match message {
            Message::Text(text) => {
                let frame: Value = serde_json::from_str(text.as_str()).unwrap();
                self.answer(socket, frame).await
            }
            Message::Close(frame) => {
                let (code, reason) = frame.map_or((1005, String::new()), |frame| {
                    (u16::from(frame.code), frame.reason.to_string())
                });
                let closes = json!({"code": code, "reason": reason});
                self.frames.push(json!({ "client closes": closes }));
                while socket.next().await.is_some() {}
                None
            }
            Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
                Some(false)
            }
        }
    }

    /// Plays the attempt's ending, once its live events are handled and
    /// the connection lasted as long as the attempt says: whether the
    /// connection is gone.
    async fn end(&mut self, socket: &mut Socket) -> bool {
        let ending = &self.attempt["ending"];
        if !ending.is_null() {
            let lasts = self.attempt["lasts"].as_f64().unwrap_or(0.0);
            self.script.update(|state| state.monotonic += lasts);
        }
        match ending["by"].as_str() {
            Some("closed") => {
                let frame = json!(["CLOSED", SUBSCRIPTION, ending["with"]]);
                self.send(socket, frame).await;
            }
            Some("close") => {
                let code = u16::try_from(ending["with"].as_u64().unwrap()).unwrap();
                self.frames
                    .push(json!({"relay closes": {"code": code, "reason": ""}}));
                let close = CloseFrame {
                    code: CloseCode::from(code),
                    reason: "".into(),
                };
                drop(socket.send(Message::Close(Some(close))).await);
            }
            Some("lost") => {
                self.frames
                    .push(json!({"relay drops the connection": true}));
                return true;
            }
            _ => {
                if self.last {
                    self.script.update(|state| state.played = true);
                }
            }
        }
        false
    }

    /// Answers a frame of the client, recorded: whether it subscribed;
    /// `None` where the answer resets the connection.
    async fn answer(&mut self, socket: &mut Socket, frame: Value) -> Option<bool> {
        self.frames.push(json!({ "client": frame.clone() }));
        let id = frame[1]["id"].as_str().unwrap_or_default().to_owned();
        match frame[0].as_str() {
            Some("AUTH") => self.script.client_sent(Value::from("AUTH")),
            Some("EVENT") => self.script.client_sent(frame[1]["kind"].clone()),
            _ => {}
        }
        match frame[0].as_str() {
            Some("AUTH") => {
                self.auth_id = id;
                if let Some(raw) = self.attempt.get("at_auth") {
                    self.send_raw(socket, &raw.clone()).await;
                    return Some(false);
                }
                if let Some(code) = self.attempt["close_at_auth"].as_u64() {
                    self.close(socket, code).await;
                    return Some(false);
                }
                let auth = &self.attempt["auth"];
                self.answered(socket, auth, Unanswered::Auth).await;
            }
            Some("EVENT") => {
                let kind = frame[1]["kind"].to_string();
                let answer = self.attempt["answers"][kind.as_str()].clone();
                if answer["resets"] == true {
                    self.frames
                        .push(json!({"relay resets the connection": true}));
                    return None;
                }
                self.answered(socket, &answer, Unanswered::Event(id)).await;
            }
            Some("REQ") => {
                for event in self.attempt["stored"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                {
                    self.sent_events += 1;
                    self.send(socket, json!(["EVENT", SUBSCRIPTION, event]))
                        .await;
                }
                self.send(socket, json!(["EOSE", SUBSCRIPTION])).await;
                return Some(true);
            }
            _ => {}
        }
        Some(false)
    }

    /// Writes the bytes `hex` spells as they are, whatever frame they
    /// make, recorded.
    async fn write(&mut self, socket: &mut Socket, hex: &str) {
        self.frames.push(json!({ "relay writes": hex }));
        let bytes: Vec<u8> = hex
            .as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let io = socket.get_mut();
        drop(io.write_all(&bytes).await);
        drop(io.flush().await);
    }

    /// Starts the closing handshake with `code`, recorded.
    async fn close(&mut self, socket: &mut Socket, code: u64) {
        let code = u16::try_from(code).unwrap();
        self.frames
            .push(json!({"relay closes": {"code": code, "reason": ""}}));
        let close = CloseFrame {
            code: CloseCode::from(code),
            reason: "".into(),
        };
        drop(socket.send(Message::Close(Some(close))).await);
    }

    /// The OK `answer` says, of the client's event: accepted with no words
    /// by default, none where it is not answered, the socket closed in its
    /// place where it `closes`, bytes written in its place where it
    /// `writes`. A wait for an OK the close ends is the source's to end: it
    /// is not marked unanswered.
    async fn answered(&mut self, socket: &mut Socket, answer: &Value, awaited: Unanswered) {
        if answer["answered"] == false {
            self.script.not_answering(awaited);
            return;
        }
        if let Some(code) = answer["closes"].as_u64() {
            self.close(socket, code).await;
            return;
        }
        if let Some(hex) = answer["writes"].as_str() {
            self.write(socket, hex).await;
            return;
        }
        let accepted = answer["accepted"].as_bool().unwrap_or(true);
        let message = answer["message"].as_str().unwrap_or_default();
        let id = match &awaited {
            Unanswered::Auth => self.auth_id.clone(),
            Unanswered::Event(id) => id.clone(),
        };
        let frame = json!(["OK", id, accepted, message]);
        let recorded = json!(["OK", "<answered id>", accepted, message]);
        self.send_as(socket, frame, recorded).await;
    }
}

/// The NOTICE of `size` bytes, its text padded: Python's capture's.
fn notice_of(size: usize) -> String {
    let (head, tail) = ("[\"NOTICE\",\"", "\"]");
    let padding = "x".repeat(size - head.len() - tail.len());
    format!("{head}{padding}{tail}")
}

/// Returns once the session is settled: subscribed, the source waiting for
/// its next heartbeat where it announces its presence, everything sent on
/// the subscription handled.
async fn settled(script: Script, handled: Handled, sent: usize, presence: bool, subscribed: bool) {
    if !subscribed {
        return std::future::pending().await;
    }
    if presence {
        script.until(|state| state.heartbeat_parked).await;
    }
    handled(sent).await;
}
