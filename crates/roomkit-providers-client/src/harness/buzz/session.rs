//! What a relay source's waits and the fake relay share in a replay: the
//! waits the source asks for, each recorded with the label Python's
//! capture gives it and taken or not as the case's script says.
//!
//! - The reconnection backoff returns once the fake is ready for the next
//!   connection, and never where the script has none left.
//! - The presence heartbeat returns while the connection's `beats` last,
//!   then never: the source is then parked.
//! - A wait for an answer returns once the fake decided not to give that
//!   answer, and never otherwise: the answer comes, and the source drops
//!   the wait. In a case the replay stops before its session settles, the
//!   wait is held: it returns once the source is stopped, as Python's
//!   capture held it.
//!
//! Each is recorded when it is asked for, an answer's once it elapsed, as
//! Python's capture records them.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};
use tokio::sync::watch;

/// A wait under way.
pub type Waiting = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Returns once the source handled this many events of its subscriptions,
/// since it started: the crate's count.
pub type Handled = Arc<dyn Fn(usize) -> Waiting + Send + Sync>;

/// An answer the fake decided not to give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unanswered {
    /// The OK of the AUTH, or the challenge itself.
    Auth,
    /// The OK of the event of this id.
    Event(String),
}

#[derive(Debug, Default)]
pub(super) struct State {
    waits: Vec<Value>,
    /// How many backoffs the source asked for.
    pub(super) backoffs: usize,
    /// The connection of the source the fake is ready for: the first is 0,
    /// a redirect followed being part of the one it redirects.
    pub(super) ready: usize,
    /// The heartbeats the connection still lets through.
    pub(super) beats: usize,
    /// Whether the presence loop of the connection waits for ever.
    pub(super) heartbeat_parked: bool,
    /// Whether the source waits for ever to connect again.
    backoff_parked: bool,
    /// Whether the last connection's script is all played.
    pub(super) played: bool,
    unanswered: Vec<Unanswered>,
    /// What the client sent, in order: `"AUTH"` for its AUTH, an event's
    /// kind for each event it published.
    sent: Vec<Value>,
    /// What the source's monotonic clock reads, in seconds: it moves only
    /// as a connection's script says it lasted.
    pub(super) monotonic: f64,
}

/// The waits of a source and the fake relay's script, shared.
#[derive(Clone, Debug)]
pub struct Script {
    state: Arc<watch::Sender<State>>,
    /// Whether the source stopped: the fake waits for no connection more.
    stop: Arc<watch::Sender<bool>>,
    /// Whether a wait for an answer is held until the source stopped.
    held: Arc<AtomicBool>,
    /// How many connections the case scripts.
    connections: usize,
}

impl Script {
    pub(super) fn new(connections: usize) -> Self {
        Self {
            state: Arc::new(watch::Sender::new(State::default())),
            stop: Arc::new(watch::Sender::new(false)),
            held: Arc::new(AtomicBool::new(false)),
            connections,
        }
    }

    pub(super) fn update(&self, change: impl FnOnce(&mut State)) {
        self.state.send_modify(change);
    }

    pub(super) async fn until(&self, holds: impl Fn(&State) -> bool) {
        let mut state = self.state.subscribe();
        drop(state.wait_for(|state| holds(state)).await);
    }

    fn record(&self, seconds: f64, from: &str) {
        self.update(|state| state.waits.push(json!({"seconds": seconds, "from": from})));
    }

    /// The reconnection backoff of `seconds`.
    pub fn backoff(&self, seconds: f64) -> Waiting {
        let script = self.clone();
        Box::pin(async move {
            script.record(seconds, "the reconnection backoff");
            let mut asked = 0;
            script.update(|state| {
                asked = state.backoffs;
                state.backoffs += 1;
            });
            if asked + 1 >= script.connections {
                script.update(|state| state.backoff_parked = true);
                return std::future::pending().await;
            }
            script.until(|state| state.ready > asked).await;
        })
    }

    /// The presence heartbeat of `seconds`.
    pub fn heartbeat(&self, seconds: f64) -> Waiting {
        let script = self.clone();
        Box::pin(async move {
            script.record(seconds, "the presence heartbeat");
            let mut beat = false;
            script.update(|state| {
                beat = state.beats > 0;
                if beat {
                    state.beats -= 1;
                } else {
                    state.heartbeat_parked = true;
                }
            });
            if !beat {
                std::future::pending::<()>().await;
            }
        })
    }

    /// buzzkit's wait for `awaited`, of `seconds`.
    pub fn unanswered(&self, awaited: Unanswered, seconds: f64) -> Waiting {
        let script = self.clone();
        Box::pin(async move {
            script
                .until(|state| state.unanswered.contains(&awaited))
                .await;
            if script.held.load(Ordering::SeqCst) {
                script.until_stopped().await;
            }
            script.update(|state| state.unanswered.retain(|marked| *marked != awaited));
            let from = match awaited {
                Unanswered::Auth => "buzzkit's wait for the AUTH's OK",
                Unanswered::Event(_) => "buzzkit's wait for an event's OK",
            };
            script.record(seconds, from);
        })
    }

    /// The source's monotonic clock, in seconds: Python's capture's, which
    /// moves only as a connection's script says it lasted.
    #[must_use]
    pub fn monotonic(&self) -> f64 {
        self.state.borrow().monotonic
    }

    /// Holds each wait for an answer until the source stopped: a case the
    /// replay stops before its session settles.
    pub fn hold_answers(&self) {
        self.held.store(true, Ordering::SeqCst);
    }

    /// Records what the client sent: `"AUTH"`, or an event's kind.
    pub(super) fn client_sent(&self, what: Value) {
        self.update(|state| state.sent.push(what));
    }

    /// Returns once the client sent `what`: `"AUTH"`, or an event of that
    /// kind.
    pub async fn until_client_sent(&self, what: &Value) {
        self.until(|state| state.sent.contains(what)).await;
    }

    pub(super) fn not_answering(&self, awaited: Unanswered) {
        self.update(|state| state.unanswered.push(awaited));
    }

    /// Returns once the script is all played and the source waits for ever:
    /// for a backoff, or in its presence loop where it announces itself.
    pub async fn finished(&self, presence: bool) {
        self.until(|state| {
            state.backoff_parked || (state.played && (!presence || state.heartbeat_parked))
        })
        .await;
    }

    /// Tells the fake the source stopped: a connection the case scripts
    /// and the source did not make is waited for no more.
    pub fn stopped(&self) {
        self.stop.send_replace(true);
    }

    /// Returns once the source stopped.
    pub(super) async fn until_stopped(&self) {
        let mut stop = self.stop.subscribe();
        drop(stop.wait_for(|stopped| *stopped).await);
    }

    /// The waits the source asked for, in order, as the fixture writes
    /// them.
    #[must_use]
    pub fn waits(&self) -> Value {
        Value::Array(self.state.borrow().waits.clone())
    }
}
