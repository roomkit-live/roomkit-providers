//! A relay source's clock and waits as a replay of recorded cases drives
//! them, outside this crate's tests: a binding's, whose fake relay plays
//! a case's script. The waits are those of the harness's script
//! (`harness::buzz::session` of `roomkit-providers-client`), each recorded
//! with the label Python's capture gives it and taken or not as the
//! script says.
//!
//! - The reconnection backoff returns once the fake is ready for the next
//!   connection ([`BuzzReplay::ready_for`]), and never where the script
//!   has none left.
//! - The presence heartbeat returns while the connection's beats last
//!   ([`BuzzReplay::connected`]), then never: the source is then parked.
//! - A wait for an answer returns once the fake decided not to give that
//!   answer ([`BuzzReplay::not_answering`]), and never otherwise. Where
//!   the answers are held ([`BuzzReplay::hold_answers`]), it returns once
//!   the source is stopped ([`BuzzReplay::stopped`]).
//!
//! Each is recorded when it is asked for, an answer's once it elapsed, as
//! Python's capture records them.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::watch;

use super::pace::{Awaited, Pace, Waiting};

/// A script's state, shared by the source's waits and the fake.
#[derive(Debug, Default)]
struct State {
    /// The waits asked for: their seconds and what asked them.
    waits: Vec<(f64, &'static str)>,
    /// How many backoffs the source asked for.
    backoffs: usize,
    /// The connection the fake is ready for: the first is 0.
    ready: usize,
    /// The heartbeats the connection still lets through.
    beats: usize,
    /// Whether the presence loop of the connection waits for ever.
    heartbeat_parked: bool,
    /// Whether the source waits for ever to connect again.
    backoff_parked: bool,
    /// Whether the last connection's script is all played.
    played: bool,
    /// The answers the fake decided not to give.
    unanswered: Vec<Awaited>,
    /// What the source's monotonic clock reads, in seconds: it moves only
    /// as a connection's script says it lasted.
    monotonic: f64,
}

/// The clock and the waits of a source a replay drives, shared with the
/// replay's fake relay.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct BuzzReplay {
    state: Arc<watch::Sender<State>>,
    /// Whether the source stopped: the fake waits for no connection more.
    stop: Arc<watch::Sender<bool>>,
    /// Whether a wait for an answer is held until the source stopped.
    held: Arc<AtomicBool>,
    /// How many connections the case scripts.
    connections: usize,
    /// Seconds since 1970: the source's clock, which never moves.
    clock: i64,
}

impl BuzzReplay {
    /// The script of a case of `connections` connections, a redirect
    /// followed being part of the one it redirects, the source's clock at
    /// `clock`, seconds since 1970.
    #[must_use]
    pub fn new(connections: usize, clock: i64) -> Self {
        Self {
            state: Arc::new(watch::Sender::new(State::default())),
            stop: Arc::new(watch::Sender::new(false)),
            held: Arc::new(AtomicBool::new(false)),
            connections,
            clock,
        }
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        self.state.send_modify(change);
    }

    async fn until(&self, holds: impl Fn(&State) -> bool) {
        let mut state = self.state.subscribe();
        drop(state.wait_for(|state| holds(state)).await);
    }

    fn record(&self, seconds: f64, from: &'static str) {
        self.update(|state| state.waits.push((seconds, from)));
    }

    /// The source's clock and waits.
    pub(crate) fn pace(&self) -> Pace {
        let clock = self.clock;
        let (backoff, heartbeat, unanswered) = (self.clone(), self.clone(), self.clone());
        let monotonic = self.clone();
        Pace {
            now: Arc::new(move || clock),
            monotonic: Arc::new(move || monotonic.state.borrow().monotonic),
            backoff: Arc::new(move |seconds| backoff.backoff(seconds)),
            heartbeat: Arc::new(move |seconds| heartbeat.heartbeat(seconds)),
            unanswered: Arc::new(move |awaited, seconds| unanswered.unanswered(awaited, seconds)),
        }
    }

    /// The reconnection backoff of `seconds`.
    fn backoff(&self, seconds: f64) -> Waiting {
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
    fn heartbeat(&self, seconds: f64) -> Waiting {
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
    fn unanswered(&self, awaited: Awaited, seconds: f64) -> Waiting {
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
                Awaited::Auth => "buzzkit's wait for the AUTH's OK",
                Awaited::Event(_) => "buzzkit's wait for an event's OK",
            };
            script.record(seconds, from);
        })
    }

    /// The fake is ready for the connection `connection`, the first 0: the
    /// backoff before it returns.
    pub fn ready_for(&self, connection: usize) {
        self.update(|state| state.ready = connection);
    }

    /// Returns once the source asked for more than `count` backoffs.
    pub async fn until_backed_off(&self, count: usize) {
        self.until(|state| state.backoffs > count).await;
    }

    /// The fake took a connection whose script lets `beats` heartbeats
    /// through.
    pub fn connected(&self, beats: usize) {
        self.update(|state| {
            state.beats = beats;
            state.heartbeat_parked = false;
        });
    }

    /// The fake gives no answer to the event `event_id`, or to the AUTH
    /// where it is `None`: buzzkit's wait for it elapses.
    pub fn not_answering(&self, event_id: Option<String>) {
        let awaited = event_id.map_or(Awaited::Auth, Awaited::Event);
        self.update(|state| state.unanswered.push(awaited));
    }

    /// The connection lasted `seconds` more on the source's monotonic
    /// clock.
    pub fn lasted(&self, seconds: f64) {
        self.update(|state| state.monotonic += seconds);
    }

    /// The last connection's script is all played.
    pub fn played(&self) {
        self.update(|state| state.played = true);
    }

    /// Holds each wait for an answer until the source stopped: a case the
    /// replay stops before its session settles.
    pub fn hold_answers(&self) {
        self.held.store(true, Ordering::SeqCst);
    }

    /// The source stopped: a held wait returns, and the fake waits for no
    /// connection more.
    pub fn stopped(&self) {
        self.stop.send_replace(true);
    }

    /// Returns once the source stopped.
    pub async fn until_stopped(&self) {
        let mut stop = self.stop.subscribe();
        drop(stop.wait_for(|stopped| *stopped).await);
    }

    /// Returns once the source waits for its next heartbeat for ever.
    pub async fn until_heartbeat_parked(&self) {
        self.until(|state| state.heartbeat_parked).await;
    }

    /// Returns once the script is all played and the source waits for ever:
    /// for a backoff, or in its presence loop where it announces itself
    /// (`presence`).
    pub async fn finished(&self, presence: bool) {
        self.until(|state| {
            state.backoff_parked || (state.played && (!presence || state.heartbeat_parked))
        })
        .await;
    }

    /// The waits the source asked for, in order: their seconds and what
    /// asked them, as Python's capture labels them.
    #[must_use]
    pub fn waits(&self) -> Vec<(f64, &'static str)> {
        self.state.borrow().waits.clone()
    }
}
