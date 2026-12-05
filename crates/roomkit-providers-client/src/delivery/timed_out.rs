//! The changes a provider tried whose try timed out: Python's
//! `roomkit.providers._timed_out_changes` (RMK-2456, HITL 27ccc950).
//!
//! A try that timed out may have reached the platform and made the change.
//! Its retry then meets the platform's answer to a change already made,
//! which is the change's success, and only then: without a timeout before
//! it, that answer is the refusal it says. A provider keeps its changes
//! whose last try timed out by the recipient the try was sent to and by
//! their event's id, which a retry of the same delivery keeps: one event
//! sent to several recipients is one change for each.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

/// The most changes kept: a retry follows its timeout closely, and a change
/// whose delivery is never retried is forgotten past this many others.
const KEPT: usize = 1024;

/// The changes whose last try timed out, by their recipient and their
/// event's id, the oldest forgotten past a bound: Python's
/// `TimedOutChanges`.
#[derive(Debug, Default)]
pub struct TimedOutChanges {
    changes: Mutex<VecDeque<(String, String)>>,
}

impl TimedOutChanges {
    /// The try of the change of `event_id` sent to `to` timed out.
    pub fn timed_out(&self, to: &str, event_id: &str) {
        let mut changes = self.changes.lock().unwrap_or_else(PoisonError::into_inner);
        changes.retain(|(recipient, id)| (recipient.as_str(), id.as_str()) != (to, event_id));
        changes.push_back((to.to_owned(), event_id.to_owned()));
        while changes.len() > KEPT {
            changes.pop_front();
        }
    }

    /// Whether this try of the change of `event_id` sent to `to` retries
    /// one that timed out, which it then forgets.
    pub fn retried(&self, to: &str, event_id: &str) -> bool {
        let mut changes = self.changes.lock().unwrap_or_else(PoisonError::into_inner);
        let found = changes
            .iter()
            .position(|(recipient, id)| (recipient.as_str(), id.as_str()) == (to, event_id));
        let Some(at) = found else {
            return false;
        };
        changes.remove(at);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A retry is told once, to its own recipient; past the bound, the
    // oldest is forgotten.
    #[test]
    fn a_timeout_is_told_to_its_one_retry_and_the_oldest_forgotten() {
        let changes = TimedOutChanges::default();
        changes.timed_out("9", "e1");
        assert!(!changes.retried("10", "e1"));
        assert!(changes.retried("9", "e1"));
        assert!(!changes.retried("9", "e1"));
        for n in 0..=KEPT {
            changes.timed_out("9", &format!("e{n}"));
        }
        assert!(!changes.retried("9", "e0"));
        assert!(changes.retried("9", &format!("e{KEPT}")));
    }
}
