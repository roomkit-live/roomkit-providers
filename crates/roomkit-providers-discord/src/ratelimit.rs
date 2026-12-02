//! Discord's rate limits, kept as discord.py keeps them: a bucket per
//! route and major parameter, then per bucket Discord names, emptied by
//! each request and filled again by Discord's headers, and a global limit
//! a 429 may set.
//!
//! Where discord.py wakes the requests waiting on a bucket one by one,
//! those here wait for the bucket's reset or for a request that frees a
//! place, whichever comes first: the requests of one caller, one at a
//! time, wait as discord.py's do.
//!
//! A bucket is timed on the monotonic clock (Tokio's), as discord.py times
//! it on its event loop's: a step of the system's clock moves no reset. A
//! reset Discord writes as a date is read against the client's clock.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::header::HeaderMap;
use tokio::sync::{Notify, OwnedMutexGuard, watch};
use tokio::time::Instant;

/// How long a bucket that no request used is kept: discord.py's.
const INACTIVE: Duration = Duration::from_secs(300);

/// The longest a request waits for a place in a bucket that names no reset:
/// discord.py's.
const LONGEST_WAIT: Duration = Duration::from_secs(30);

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
    pub(crate) fn bucket(&self, route: &str, major: &str, now: Instant) -> Taken {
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
    /// discord.py's `_sleeping` lock: held by the one request that waits for
    /// the bucket to fill again, released however that wait ends.
    sleeping: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Debug)]
struct State {
    limit: i64,
    remaining: i64,
    /// The requests under way.
    outgoing: i64,
    /// How long until the bucket fills again, in seconds.
    reset_after: f64,
    /// When it fills again.
    expires: Option<Instant>,
    /// Whether Discord's headers were read once.
    dirty: bool,
    last_request: Option<Instant>,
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
            last_request: None,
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

/// A place freed in a bucket, which a request told to wait awaits.
pub(crate) type Freed<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// What a request does to take its place in a bucket.
pub(crate) enum Place<'a> {
    /// It has its place.
    Taken,
    /// It waits this long, or until a place is freed (the future, which a
    /// place freed from the moment it was told to wait completes), then
    /// asks again.
    Wait(Duration, Freed<'a>),
}

/// A request waiting for its bucket to fill again: discord.py's
/// `_refresh`, under the bucket's `_sleeping` lock. Dropped before
/// [`Sleep::refilled`], as a request cancelled during its wait, it frees
/// the lock and fills nothing, as discord.py's `async with` does.
pub(crate) struct Sleep {
    /// How long it waits.
    pub(crate) wait: Duration,
    bucket: Arc<Bucket>,
    _sleeping: OwnedMutexGuard<()>,
}

impl Sleep {
    /// The wait is over: the bucket is filled again, and the requests
    /// waiting for it are woken.
    pub(crate) fn refilled(self) {
        let Self { bucket, .. } = self;
        bucket.state().reset();
        bucket.freed.notify_waiters();
    }
}

impl Bucket {
    /// A bucket a request is about to use at `now`.
    fn used_at(now: Instant) -> Self {
        let bucket = Self::default();
        bucket.state().last_request = Some(now);
        bucket
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn inactive(&self, now: Instant) -> bool {
        let state = self.state();
        let idle = state
            .last_request
            .is_none_or(|last| now.saturating_duration_since(last) >= INACTIVE);
        idle && state.outgoing == 0 && self.sleeping.try_lock().is_ok()
    }

    /// A request asks for its place at `now`: discord.py's `acquire`.
    pub(crate) fn acquire(&self, now: Instant) -> Place<'_> {
        // Made before the state is read, so that a place freed from then on
        // is not missed (a `Notified` is woken by `notify_waiters` from its
        // making).
        let mut freed = Box::pin(self.freed.notified());
        freed.as_mut().enable();
        let mut state = self.state();
        state.last_request = Some(now);
        if state.expires.is_some_and(|expires| now > expires) {
            state.reset();
        }
        if state.remaining > 0 {
            state.remaining -= 1;
            state.outgoing += 1;
            return Place::Taken;
        }
        let wait = state.expires.map_or(LONGEST_WAIT, |expires| {
            expires.saturating_duration_since(now)
        });
        Place::Wait(wait, freed)
    }

    /// A request waited for its place and none was freed: it waits for the
    /// bucket to fill again behind the request that may wait already, as
    /// discord.py's `_refresh` takes the `_sleeping` lock.
    pub(crate) async fn refreshing(self: &Arc<Self>) -> Sleep {
        let sleeping = Arc::clone(&self.sleeping).lock_owned().await;
        Sleep {
            wait: seconds(self.state().reset_after),
            bucket: Arc::clone(self),
            _sleeping: sleeping,
        }
    }

    /// Reads Discord's rate-limit headers of an answer at `now`, `wall` the
    /// client's clock, which a reset written as a date is read against:
    /// discord.py's `update`.
    pub(crate) fn update(&self, headers: &HeaderMap, now: Instant, wall: f64) {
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
            .or_else(|| float("x-ratelimit-reset").map(|reset| reset - wall));
        state.reset_after = reset_after.unwrap_or(0.0);
        state.expires = Some(now + seconds(state.reset_after));
    }

    /// A request ends, answered or dropped: discord.py's `__aexit__`. Where
    /// it leaves the bucket empty and no request waits for it already, the
    /// wait before it fills again, which the request takes before it
    /// returns, then calls [`Sleep::refilled`]; else the requests waiting
    /// are woken.
    pub(crate) fn release(self: &Arc<Self>) -> Option<Sleep> {
        let mut state = self.state();
        state.outgoing -= 1;
        let tokens = state.remaining - state.outgoing;
        let Ok(sleeping) = Arc::clone(&self.sleeping).try_lock_owned() else {
            return None;
        };
        if tokens <= 0 {
            return Some(Sleep {
                wait: seconds(state.reset_after),
                bucket: Arc::clone(self),
                _sleeping: sleeping,
            });
        }
        drop((state, sleeping));
        self.freed.notify_waiters();
        None
    }
}

/// `wait` seconds, none where it is not above zero.
pub(crate) fn seconds(wait: f64) -> Duration {
    Duration::try_from_secs_f64(wait.max(0.0)).unwrap_or(Duration::ZERO)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use futures_util::FutureExt as _;
    use reqwest::header::{HeaderMap, HeaderValue};
    use tokio::time::Instant;

    use super::{Bucket, Limits, Place};

    fn headers(limit: &str, remaining: &str, reset_after: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        let mut put = |name: &'static str, value: &str| {
            headers.insert(name, HeaderValue::from_str(value).unwrap());
        };
        put("x-ratelimit-limit", limit);
        put("x-ratelimit-remaining", remaining);
        put("x-ratelimit-reset-after", reset_after);
        headers
    }

    fn taken(place: &Place<'_>) -> bool {
        matches!(place, Place::Taken)
    }

    /// A bucket a request took and emptied, whose reset is `reset_after`.
    fn emptied(reset_after: &str) -> (Arc<Bucket>, Instant) {
        let (bucket, now) = (Arc::new(Bucket::default()), Instant::now());
        assert!(taken(&bucket.acquire(now)));
        bucket.update(&headers("1", "0", reset_after), now, 0.0);
        (bucket, now)
    }

    // discord.py waits a bucket's reset-after where a request leaves it
    // empty, then fills it again.
    #[test]
    fn a_request_that_empties_its_bucket_waits_for_its_reset() {
        let (bucket, now) = (Arc::new(Bucket::default()), Instant::now());
        assert!(taken(&bucket.acquire(now)));
        bucket.update(&headers("5", "0", "1.5"), now, 0.0);
        let sleep = bucket.release().unwrap();
        assert_eq!(sleep.wait, Duration::from_millis(1500));
        sleep.refilled();
        for _ in 0..5 {
            assert!(taken(&bucket.acquire(now)));
        }
        assert!(!taken(&bucket.acquire(now)));
    }

    // A place freed between a request told to wait and its first look at
    // the bucket wakes it: discord.py's waiter is in the queue before it
    // waits.
    #[test]
    fn a_place_freed_once_a_request_is_told_to_wait_wakes_it() {
        let (bucket, now) = (Arc::new(Bucket::default()), Instant::now());
        assert!(taken(&bucket.acquire(now)));
        let Place::Wait(_, freed) = bucket.acquire(now) else {
            panic!("a second request waits for the first");
        };
        bucket.update(&headers("5", "4", "1"), now, 0.0);
        assert!(bucket.release().is_none(), "places are left");
        assert!(
            freed.now_or_never().is_some(),
            "the waiter missed the place"
        );
    }

    // discord.py's waiter whose wait ends refreshes the bucket under its
    // `_sleeping` lock: behind the request that waits for the bucket's
    // reset, never before it.
    #[test]
    fn a_waiter_fills_no_bucket_while_another_request_waits_for_its_reset() {
        let (bucket, now) = emptied("10");
        let sleep = bucket.release().unwrap();
        assert!(!taken(&bucket.acquire(now)));
        let mut refreshing = Box::pin(bucket.refreshing());
        assert!(
            refreshing.as_mut().now_or_never().is_none(),
            "a waiter refreshed the bucket while another request slept on it"
        );
        assert!(!taken(&bucket.acquire(now)), "the bucket filled early");
        sleep.refilled();
        let after = refreshing.now_or_never().expect("the sleeper is done");
        assert_eq!(after.wait, Duration::ZERO, "the bucket is filled already");
    }

    // The refill of a bucket wakes the requests waiting for a place.
    #[test]
    fn a_refill_wakes_the_requests_waiting() {
        let (bucket, now) = emptied("10");
        let sleep = bucket.release().unwrap();
        let Place::Wait(_, freed) = bucket.acquire(now) else {
            panic!("the bucket is empty");
        };
        sleep.refilled();
        assert!(freed.now_or_never().is_some(), "the refill woke no one");
        assert!(taken(&bucket.acquire(now)));
    }

    #[test]
    fn a_bucket_is_found_under_the_name_discord_gives_it() {
        let (limits, now) = (Limits::new(), Instant::now());
        let route = "POST /channels/{channel_id}/messages";
        let taken = limits.bucket(route, "111", now);
        limits.named(&taken, route, "111", "abc");
        let again = limits.bucket(route, "111", now);
        assert!(Arc::ptr_eq(&taken.bucket, &again.bucket));
        let other = limits.bucket(route, "112", now);
        assert!(!Arc::ptr_eq(&taken.bucket, &other.bucket));
    }
}
