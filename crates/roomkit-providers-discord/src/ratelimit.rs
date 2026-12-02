//! Discord's rate limits, kept as discord.py keeps them: a bucket per
//! route and major parameter, then per bucket Discord names, emptied by
//! each request and filled again by Discord's headers, and a global limit
//! a 429 may set.
//!
//! Where discord.py wakes the requests waiting on a bucket one by one,
//! those here wait for the bucket's reset or for a request that frees a
//! place, whichever comes first: the requests of one caller, one at a
//! time, wait as discord.py's do.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::header::HeaderMap;
use tokio::sync::{Notify, watch};

/// How long a bucket that no request used is kept, in seconds: discord.py's.
const INACTIVE: f64 = 300.0;

/// The longest a request waits for a place in a bucket that names no reset,
/// in seconds: discord.py's.
const LONGEST_WAIT: f64 = 30.0;

/// The rate limits of one bot.
#[derive(Debug)]
pub(crate) struct Limits {
    buckets: Mutex<Buckets>,
    /// Whether a global limit holds every request back.
    global: watch::Sender<bool>,
}

#[derive(Debug, Default)]
struct Buckets {
    /// The bucket Discord named for each route.
    hashes: HashMap<String, String>,
    by_key: HashMap<String, Arc<Bucket>>,
}

/// The bucket of a request, and what was known of it when it began.
pub(crate) struct Taken {
    pub(crate) bucket: Arc<Bucket>,
    /// The key it was found under.
    key: String,
    /// The bucket Discord named for the route then.
    hash: Option<String>,
}

impl Limits {
    pub(crate) fn new() -> Self {
        Self {
            buckets: Mutex::new(Buckets::default()),
            global: watch::Sender::new(false),
        }
    }

    fn buckets(&self) -> MutexGuard<'_, Buckets> {
        self.buckets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The bucket of a request of the route `route` (its method and its
    /// path's template) whose major parameter is `major`, at `now`: those
    /// no request used for a while forgotten.
    pub(crate) fn bucket(&self, route: &str, major: &str, now: f64) -> Taken {
        let mut buckets = self.buckets();
        buckets.by_key.retain(|_, bucket| !bucket.inactive(now));
        let hash = buckets.hashes.get(route).cloned();
        let key = match &hash {
            Some(hash) => format!("{hash}:{major}"),
            None => format!("{route}:{major}"),
        };
        let bucket = buckets.by_key.entry(key.clone());
        let bucket = bucket.or_insert_with(|| Arc::new(Bucket::used_at(now)));
        Taken {
            bucket: Arc::clone(bucket),
            key,
            hash,
        }
    }

    /// Discord named `named` the bucket of `taken`, a request of `route`
    /// whose major parameter is `major`: the bucket is found under that
    /// name from then on.
    pub(crate) fn named(&self, taken: &Taken, route: &str, major: &str, named: &str) {
        if taken.hash.as_deref() == Some(named) {
            return;
        }
        let mut buckets = self.buckets();
        let renamed = format!("{named}:{major}");
        if taken.hash.is_some() {
            buckets.hashes.insert(route.to_owned(), named.to_owned());
            buckets.by_key.insert(renamed, Arc::clone(&taken.bucket));
            buckets.by_key.remove(&taken.key);
        } else if !buckets.hashes.contains_key(route) {
            buckets.hashes.insert(route.to_owned(), named.to_owned());
            buckets.by_key.insert(renamed, Arc::clone(&taken.bucket));
        }
    }

    /// Returns once no global limit holds.
    pub(crate) async fn global_over(&self) {
        let mut held = self.global.subscribe();
        drop(held.wait_for(|held| !*held).await);
    }

    /// Holds every request back until the hold returned is dropped.
    pub(crate) fn hold_all(&self) -> GlobalHold<'_> {
        self.global.send_replace(true);
        GlobalHold(self)
    }
}

/// A global limit: every request waits until it is dropped.
pub(crate) struct GlobalHold<'a>(&'a Limits);

impl Drop for GlobalHold<'_> {
    fn drop(&mut self) {
        self.0.global.send_replace(false);
    }
}

/// One bucket: discord.py's `Ratelimit`.
#[derive(Debug, Default)]
pub(crate) struct Bucket {
    state: Mutex<State>,
    /// Wakes the requests waiting for a place.
    freed: Notify,
}

#[derive(Debug)]
struct State {
    limit: i64,
    remaining: i64,
    /// The requests under way.
    outgoing: i64,
    /// How long until the bucket fills again, in seconds.
    reset_after: f64,
    /// When it fills again, by the client's clock.
    expires: Option<f64>,
    /// Whether Discord's headers were read once.
    dirty: bool,
    /// Whether a request waits for the bucket to fill again.
    sleeping: bool,
    last_request: f64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            limit: 1,
            remaining: 1,
            outgoing: 0,
            reset_after: 0.0,
            expires: None,
            dirty: false,
            sleeping: false,
            last_request: f64::NEG_INFINITY,
        }
    }
}

impl State {
    fn reset(&mut self) {
        self.remaining = self.limit - self.outgoing;
        self.expires = None;
        self.reset_after = 0.0;
        self.dirty = false;
    }
}

/// What a request does to take its place in a bucket.
pub(crate) enum Place {
    /// It has its place.
    Taken,
    /// It waits this long, or until a place is freed, then asks again.
    Wait(Duration),
}

impl Bucket {
    /// A bucket a request is about to use at `now`.
    fn used_at(now: f64) -> Self {
        let bucket = Self::default();
        bucket.state().last_request = now;
        bucket
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn inactive(&self, now: f64) -> bool {
        let state = self.state();
        now - state.last_request >= INACTIVE && state.outgoing == 0 && !state.sleeping
    }

    /// A request asks for its place at `now`: discord.py's `acquire`.
    pub(crate) fn acquire(&self, now: f64) -> Place {
        let mut state = self.state();
        state.last_request = now;
        if state.expires.is_some_and(|expires| now > expires) {
            state.reset();
        }
        if state.remaining > 0 {
            state.remaining -= 1;
            state.outgoing += 1;
            return Place::Taken;
        }
        let wait = state.expires.map_or(LONGEST_WAIT, |expires| expires - now);
        Place::Wait(seconds(wait))
    }

    /// A request waited for its place: the bucket is filled again.
    pub(crate) fn waited(&self) {
        self.state().reset();
        self.freed.notify_waiters();
    }

    /// Returns once a request frees a place.
    pub(crate) async fn freed(&self) {
        self.freed.notified().await;
    }

    /// Reads Discord's rate-limit headers of an answer at `now`:
    /// discord.py's `update`.
    pub(crate) fn update(&self, headers: &HeaderMap, now: f64) {
        let read = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
        let int = |name: &str| read(name).and_then(|value| value.trim().parse::<i64>().ok());
        let float = |name: &str| read(name).and_then(|value| value.trim().parse::<f64>().ok());
        let mut state = self.state();
        state.limit = int("x-ratelimit-limit").unwrap_or(1);
        let remaining = int("x-ratelimit-remaining").unwrap_or(0);
        state.remaining = if state.dirty {
            remaining.min(state.limit - state.outgoing)
        } else {
            state.dirty = true;
            remaining
        };
        let reset_after = float("x-ratelimit-reset-after")
            .or_else(|| float("x-ratelimit-reset").map(|reset| reset - now));
        state.reset_after = reset_after.unwrap_or(0.0);
        state.expires = Some(now + state.reset_after);
    }

    /// A request ends: discord.py's `__aexit__`. The wait before the
    /// bucket fills again where it ended it empty, which the request takes
    /// before it returns, then calls [`Bucket::refilled`].
    pub(crate) fn release(&self) -> Option<Duration> {
        let mut state = self.state();
        state.outgoing -= 1;
        let tokens = state.remaining - state.outgoing;
        if state.sleeping {
            return None;
        }
        if tokens <= 0 {
            state.sleeping = true;
            return Some(seconds(state.reset_after));
        }
        drop(state);
        self.freed.notify_waiters();
        None
    }

    /// The bucket emptied by a request filled again.
    pub(crate) fn refilled(&self) {
        let mut state = self.state();
        state.reset();
        state.sleeping = false;
        drop(state);
        self.freed.notify_waiters();
    }

    /// A request ended without its release, cancelled: its place is freed.
    pub(crate) fn abandoned(&self) {
        self.state().outgoing -= 1;
        self.freed.notify_waiters();
    }
}

/// `wait` seconds, none where it is not above zero.
pub(crate) fn seconds(wait: f64) -> Duration {
    Duration::try_from_secs_f64(wait.max(0.0)).unwrap_or(Duration::ZERO)
}

#[cfg(test)]
mod tests {
    use reqwest::header::{HeaderMap, HeaderValue};

    use super::{Bucket, Limits, Place};

    fn headers(remaining: &str, reset_after: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-limit", HeaderValue::from_static("5"));
        headers.insert(
            "x-ratelimit-remaining",
            HeaderValue::from_str(remaining).unwrap(),
        );
        headers.insert(
            "x-ratelimit-reset-after",
            HeaderValue::from_str(reset_after).unwrap(),
        );
        headers
    }

    // discord.py waits a bucket's reset-after where a request leaves it
    // empty, then fills it again.
    #[test]
    fn a_request_that_empties_its_bucket_waits_for_its_reset() {
        let bucket = Bucket::default();
        assert!(matches!(bucket.acquire(0.0), Place::Taken));
        bucket.update(&headers("0", "1.5"), 0.0);
        assert_eq!(bucket.release().map(|wait| wait.as_secs_f64()), Some(1.5));
        bucket.refilled();
        for _ in 0..5 {
            assert!(matches!(bucket.acquire(0.0), Place::Taken));
        }
        assert!(matches!(bucket.acquire(0.0), Place::Wait(_)));
    }

    #[test]
    fn a_bucket_is_found_under_the_name_discord_gives_it() {
        let limits = Limits::new();
        let route = "POST /channels/{channel_id}/messages";
        let taken = limits.bucket(route, "111", 0.0);
        limits.named(&taken, route, "111", "abc");
        let again = limits.bucket(route, "111", 1.0);
        assert!(std::sync::Arc::ptr_eq(&taken.bucket, &again.bucket));
        let other = limits.bucket(route, "112", 1.0);
        assert!(!std::sync::Arc::ptr_eq(&taken.bucket, &other.bucket));
    }
}
