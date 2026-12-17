//! Track numbers are local to the camera. Only count increases are evidence
//! for an arrival. Replacing a track at the same count proves nothing.
use std::{collections::BTreeSet, time::Duration};
use tokio::time::Instant;

const SAMPLE: Duration = Duration::from_millis(250);
const STALE: Duration = Duration::from_secs(2);
const RECENT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct History {
    last: Option<Instant>,
    previous: BTreeSet<u64>,
    confirmed: Option<(Instant, usize)>,
    consecutive: u8,
    increase: Option<(Instant, usize, usize)>,
}

impl History {
    pub(super) fn due(&self, now: Instant) -> bool {
        self.last.is_none_or(|t| now.duration_since(t) >= SAMPLE)
    }

    pub(super) fn observe(&mut self, now: Instant, ids: BTreeSet<u64>) -> Option<usize> {
        if self.last.is_some_and(|t| now.duration_since(t) >= STALE)
            || self
                .confirmed
                .is_some_and(|(t, _)| now.duration_since(t) >= STALE)
        {
            *self = Self::default();
        }
        let count = ids.len();
        self.consecutive = if self.previous == ids {
            self.consecutive.saturating_add(1)
        } else {
            1
        };
        self.previous = ids;
        self.last = Some(now);
        // Require two matching samples for an increase. Allow the detector
        // to recover from two misses before confirming a lower count.
        let old = self.confirmed.map(|(_, count)| count);
        if old == Some(count) {
            self.confirmed = Some((now, count));
            return None;
        }
        let required = if old.is_some_and(|n| count < n) { 3 } else { 2 };
        if self.consecutive < required {
            return None;
        }
        if let Some(old) = old
            && count > old
        {
            self.increase = Some((now, old, count));
        }
        self.confirmed = Some((now, count));
        Some(count)
    }

    pub(super) fn report(&self, now: Instant) -> Option<String> {
        let (seen, count) = self.confirmed?;
        if now.duration_since(seen) >= STALE {
            return None;
        }
        let recent = match self.increase {
            Some((time, old, new)) if now.duration_since(time) < RECENT => {
                format!("The visible count rose from {old} to {new} within the last ten seconds.")
            }
            _ => "No recent increase detected. Physical entry or exit is unknown.".to_owned(),
        };
        Some(format!("People visible now: {count}. {recent}"))
    }
}
