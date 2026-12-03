//! A local fake of a Buzz relay's WebSocket, as Python's capture served
//! it: each connection the source makes is answered as the case's next
//! attempt says, and every frame is recorded in the order the fake saw it,
//! with the `Host` and the path the upgrade named, its `Authorization`
//! where it sent one, and the extensions it offered where it offered any:
//! the fake agrees to none, so every frame is sent and read plain.
//!
//! The fake listens on its port, on another (where a redirect may send the
//! source) and, given the TLS of a server, on a third over TLS: whatever
//! connection comes takes the next attempt. An attempt may refuse the
//! upgrade, with a `Location` or not, or redirect it: a redirect the
//! source follows leads to its next connection with no backoff between,
//! one it does not to a backoff, as any other connection's end. An attempt
//! `unreached` takes no connection: what stands before the relay fails it.
//!
//! The fake sends AUTH first (`roomkit-capture-challenge-<n>`, the n-th
//! connection), answers each event with an OK (the case's `answers` by
//! kind, accepted by default), and answers REQ with the stored events and
//! EOSE at once. The session is settled once the source waits for its
//! next heartbeat (where it announces its presence) and handled what it
//! received: then the live events are sent one at a time, each once the
//! one before was handled, then the attempt's ending.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;

use super::reach::Ports;
use super::served::Served;
use super::session::{Handled, Script};
use super::signed::signed_written;
use super::{Verifies, now};

/// The subscription buzzkit opens.
pub(super) const SUBSCRIPTION: &str = "sub";

/// A fake relay serving a case's attempts.
#[derive(Debug)]
pub struct RelayFake {
    address: SocketAddr,
    ports: Ports,
    script: Script,
    connections: Arc<Mutex<Vec<Value>>>,
    task: Option<JoinHandle<()>>,
    since: i64,
}

impl RelayFake {
    /// The fake serving `attempts`, a case's, in order; `handled` returns
    /// once the source handled so many events; `presence`, whether the
    /// source announces its presence, which a session waits for before it
    /// is settled; `tls`, the TLS of its port over TLS, which it has only
    /// where it is given one.
    pub async fn serving(
        attempts: &[Value],
        handled: Handled,
        presence: bool,
        tls: Option<Arc<rustls::ServerConfig>>,
    ) -> Self {
        let bound = || TcpListener::bind("127.0.0.1:0");
        let listener = bound().await.unwrap();
        let address = listener.local_addr().unwrap();
        let other = bound().await.unwrap();
        let secure = match tls {
            Some(tls) => Some((bound().await.unwrap(), TlsAcceptor::from(tls))),
            None => None,
        };
        let port_of = |listener: &TcpListener| listener.local_addr().unwrap().port();
        let ports = Ports {
            relay: address.port(),
            other: port_of(&other),
            tls: secure.as_ref().map_or(0, |(listener, _)| port_of(listener)),
            ..Ports::default()
        };
        // Nothing listens for a first attempt refused, from the start.
        let listeners = Listeners {
            main: (attempts[0]["refused"] != true).then_some(listener),
            other,
            secure,
        };
        // A redirect followed is part of the connection it redirects.
        let made = attempts
            .iter()
            .filter(|attempt| attempt["redirect"].is_null());
        let script = Script::new(made.count());
        let connections = Arc::new(Mutex::new(Vec::new()));
        let driver = Driver {
            address,
            ports,
            attempts: attempts.to_vec(),
            script: script.clone(),
            connections: Arc::clone(&connections),
            handled,
            presence,
        };
        let task = tokio::spawn(driver.run(listeners));
        Self {
            address,
            ports,
            script,
            connections,
            task: Some(task),
            since: now(),
        }
    }

    /// The fake's port.
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.address.port()
    }

    /// The fake's ports: its own, its other, and its port over TLS where it
    /// has one.
    #[must_use]
    pub const fn ports(&self) -> Ports {
        self.ports
    }

    /// What the source's waits share with the fake.
    #[must_use]
    pub fn script(&self) -> Script {
        self.script.clone()
    }

    /// The connections the fake took, once each ended and the source
    /// stopped ([`Script::stopped`]), as the fixture writes them: their
    /// `Host`, path, `Authorization`, offered extensions and frames, each
    /// event the client signed written `<id>`, `<sig>` and `<now>` once it
    /// checked, the fake's ports written as their placeholders.
    pub async fn connections<V: Verifies>(&mut self) -> Value {
        if let Some(task) = self.task.take() {
            task.await.unwrap();
        }
        let within = self.since..=now();
        let mut connections = self.connections.lock().unwrap().clone();
        for connection in &mut connections {
            let host = connection["host"].as_str().unwrap_or_default();
            connection["host"] = Value::from(self.ports.written(host));
            for frame in connection["frames"].as_array_mut().into_iter().flatten() {
                if let Some(sent) = frame.get_mut("client") {
                    client_frame_written::<V>(sent, &self.ports, &within);
                }
            }
        }
        Value::Array(connections)
    }
}

impl Drop for RelayFake {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// A frame the client sent, as the fixture writes it: the event of an AUTH
/// or an EVENT once checked, the relay URL an AUTH names with its port's
/// placeholder.
fn client_frame_written<V: Verifies>(
    frame: &mut Value,
    ports: &Ports,
    within: &std::ops::RangeInclusive<i64>,
) {
    let Some(items) = frame.as_array_mut() else {
        return;
    };
    let signed = matches!(
        items.first().and_then(Value::as_str),
        Some("AUTH" | "EVENT")
    );
    let Some(event) = items.get_mut(1).filter(|_| signed) else {
        return;
    };
    let mut written = event.clone();
    for tag in written["tags"].as_array_mut().into_iter().flatten() {
        if tag[0] == "relay"
            && let Some(url) = tag[1].as_str()
        {
            tag[1] = Value::from(ports.written(url));
        }
    }
    // The relay tag is signed as sent: the event is checked as sent.
    let mut checked = event.clone();
    if signed_written::<V>(&mut checked, within) {
        for name in ["id", "sig", "created_at"] {
            written[name] = checked[name].clone();
        }
        *event = written;
    }
}

/// A connection the fake serves: plain, or TLS over one.
pub(super) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Io for S {}

/// What the fake listens on: its port (none while an attempt is refused),
/// its other, and its port over TLS where it has one.
struct Listeners {
    main: Option<TcpListener>,
    other: TcpListener,
    secure: Option<(TcpListener, TlsAcceptor)>,
}

impl Listeners {
    /// The next connection, wherever it comes: closed with no linger where
    /// it `resets`, so that the client reads a reset once it is dropped.
    async fn accepted(&self, resets: bool) -> Box<dyn Io> {
        let main = async {
            match &self.main {
                Some(listener) => listener.accept().await,
                None => std::future::pending().await,
            }
        };
        let secure = async {
            match &self.secure {
                Some((listener, _)) => listener.accept().await,
                None => std::future::pending().await,
            }
        };
        let (stream, tls) = tokio::select! {
            accepted = main => (accepted.unwrap().0, None),
            accepted = self.other.accept() => (accepted.unwrap().0, None),
            accepted = secure => (accepted.unwrap().0, self.secure.as_ref().map(|(_, tls)| tls)),
        };
        stream.set_nodelay(true).unwrap();
        if resets {
            stream.set_zero_linger().unwrap();
        }
        match tls {
            Some(tls) => Box::new(tls.accept(stream).await.unwrap()),
            None => Box::new(stream),
        }
    }
}

/// Whether `attempt` resets its connection in place of an answer.
fn resets(attempt: &Value) -> bool {
    attempt["answers"]
        .as_object()
        .is_some_and(|answers| answers.values().any(|answer| answer["resets"] == true))
}

/// The fake's task: one attempt after the other.
struct Driver {
    address: SocketAddr,
    ports: Ports,
    attempts: Vec<Value>,
    script: Script,
    connections: Arc<Mutex<Vec<Value>>>,
    handled: Handled,
    presence: bool,
}

impl Driver {
    async fn run(self, mut listeners: Listeners) {
        let mut taken = 0;
        // The source's connections made so far, a redirect followed being
        // part of the one it redirects.
        let mut made = 0;
        let last = self.attempts.len() - 1;
        for (at, attempt) in self.attempts.iter().enumerate() {
            if attempt["refused"] == true {
                listeners.main = None;
            } else if listeners.main.is_none() {
                listeners.main = Some(TcpListener::bind(self.address).await.unwrap());
            }
            self.script.update(|state| state.ready = made);
            if attempt["refused"] != true && attempt["unreached"] != true {
                let stream = tokio::select! {
                    stream = listeners.accepted(resets(attempt)) => stream,
                    () = self.script.until_stopped() => return,
                };
                taken += 1;
                let served = Served {
                    attempt,
                    number: taken,
                    last: at == last,
                    ports: &self.ports,
                    script: &self.script,
                    handled: &self.handled,
                    presence: self.presence,
                    frames: Vec::new(),
                    sent_events: 0,
                    auth_id: String::new(),
                };
                let connection = served.run(stream).await;
                self.connections.lock().unwrap().push(connection);
            }
            if at == last {
                // The fake listens until the case ends, as Python's does: a
                // connection that sends nothing (a request the client
                // refuses to send) finds it there.
                self.script.until_stopped().await;
                return;
            }
            if attempt["redirect"].is_null() {
                // The next attempt is made ready once the source waits to
                // connect again.
                tokio::select! {
                    () = self.script.until(|state| state.backoffs > made) => made += 1,
                    () = self.script.until_stopped() => return,
                }
            }
        }
    }
}
