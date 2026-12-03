//! The relay source's clocks and waits: the reconnection backoff, the
//! presence heartbeat, and buzzkit's waits for an answer. A replay sets
//! them, so that each is kept and none is taken.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A wait under way.
pub(crate) type Waiting = Pin<Box<dyn Future<Output = ()> + Send>>;

/// How long buzzkit waits for the relay to answer: the AUTH, and each
/// event published on the WebSocket.
pub(crate) const ANSWER_TIMEOUT: f64 = 20.0;

/// What a wait for an answer awaits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Awaited {
    /// The NIP-42 authentication: the relay's challenge, then its OK.
    Auth,
    /// The OK of the event of this id.
    Event(String),
}

/// The source's clock and waits.
#[derive(Clone)]
pub(crate) struct Pace {
    /// Seconds since 1970: when the source started, the staleness gate of
    /// the owner's commands.
    pub(crate) now: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// Seconds on a monotonic clock: how long a connection lasted.
    pub(crate) monotonic: Arc<dyn Fn() -> f64 + Send + Sync>,
    /// The wait before the source connects again, of these seconds.
    pub(crate) backoff: Arc<dyn Fn(f64) -> Waiting + Send + Sync>,
    /// The wait between two presence heartbeats, of these seconds.
    pub(crate) heartbeat: Arc<dyn Fn(f64) -> Waiting + Send + Sync>,
    /// The longest wait for the answer awaited, of these seconds: it ends
    /// once that answer is given up.
    pub(crate) unanswered: Arc<dyn Fn(Awaited, f64) -> Waiting + Send + Sync>,
}

impl Default for Pace {
    /// The machine's clock, and waits that take their time.
    fn default() -> Self {
        let sleep = |seconds: f64| -> Waiting {
            Box::pin(tokio::time::sleep(Duration::from_secs_f64(seconds)))
        };
        let origin = tokio::time::Instant::now();
        Self {
            monotonic: Arc::new(move || {
                let since = tokio::time::Instant::now().saturating_duration_since(origin);
                since.as_secs_f64()
            }),
            now: Arc::new(|| {
                let since = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default();
                i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
            }),
            backoff: Arc::new(sleep),
            heartbeat: Arc::new(sleep),
            unanswered: Arc::new(move |_, seconds| sleep(seconds)),
        }
    }
}

impl std::fmt::Debug for Pace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pace").finish_non_exhaustive()
    }
}
