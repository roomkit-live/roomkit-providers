//! The wait before a relay source connects again: Python's backoff.
//!
//! It starts at 1 second and doubles after each wait, up to 30. It starts
//! again from 1 second after a connection that lasted 30 seconds, or after
//! the relay restarted (close 1012); a connection that ends sooner, a relay
//! that accepts the AUTH then closes among them, or a connection refused,
//! keeps it doubling.

/// The first wait before a connection is made again, in seconds.
const INITIAL_BACKOFF: f64 = 1.0;

/// The longest wait before a connection is made again.
const MAX_BACKOFF: f64 = 30.0;

/// How long a connection lasts to start the backoff again: Python's
/// `_LASTING_CONNECTION`, the longest wait.
pub(super) const LASTING_CONNECTION: f64 = MAX_BACKOFF;

/// The waits of a source between its connections.
#[derive(Debug)]
pub(super) struct Backoff {
    next: f64,
}

impl Backoff {
    pub(super) const fn new() -> Self {
        Self {
            next: INITIAL_BACKOFF,
        }
    }

    /// The wait after a connection ended: the first again where the relay
    /// `restarted` or the connection `lasted`, else the next. The one after
    /// it is twice as long, up to the longest.
    pub(super) fn after(&mut self, restarted: bool, lasted: bool) -> f64 {
        if restarted || lasted {
            self.next = INITIAL_BACKOFF;
        }
        let wait = self.next;
        self.next = (self.next * 2.0).min(MAX_BACKOFF);
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::{Backoff, LASTING_CONNECTION};

    // Python's test_the_backoff_starts_again_only_after_a_lasting_connection:
    // connections of 5, 5 and 40 s, one refused, one of 5 s closed with
    // 1012, one of 5 s.
    #[test]
    fn the_backoff_starts_again_only_after_a_lasting_connection() {
        let connections = [
            (Some(5.0), false),
            (Some(5.0), false),
            (Some(40.0), false),
            (None, false),
            (Some(5.0), true),
            (Some(5.0), false),
        ];
        let mut backoff = Backoff::new();
        let waits: Vec<f64> = connections
            .into_iter()
            .map(|(lasted, restarted)| {
                let lasted = lasted.is_some_and(|seconds| seconds >= LASTING_CONNECTION);
                backoff.after(restarted, lasted)
            })
            .collect();
        assert_eq!(waits, [1.0, 2.0, 1.0, 2.0, 1.0, 2.0]);
    }
}
