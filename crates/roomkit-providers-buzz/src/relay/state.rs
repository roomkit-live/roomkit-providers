//! Where a relay source stands: Python's `BaseSourceProvider` status, its
//! error and its count of messages.

use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Serialize;

/// Where a relay source stands: Python's `SourceStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum RelayStatus {
    /// Not started, or stopped.
    Stopped,
    /// Started, its first connection not made yet.
    Connecting,
    /// Connected and authenticated: it reads the channel.
    Connected,
    /// Waiting to connect again, its connection lost or refused.
    Reconnecting,
    /// Its last connection failed: [`BuzzRelay::error`](crate::BuzzRelay::error)
    /// says why. It still connects again, unless the relay closed for good
    /// (the community was deleted).
    Error,
}

/// What a source's status changes are told to, as Python's status listener
/// is: each change, and the error then. A replay's: a host reads
/// [`BuzzRelay::status`](crate::BuzzRelay::status) instead.
#[cfg(test)]
pub(crate) type Listener = Box<dyn Fn(RelayStatus, Option<&str>) + Send + Sync>;

/// A source's status, shared by its handle and its task.
#[derive(Default)]
pub(crate) struct Shared {
    state: Mutex<State>,
    #[cfg(test)]
    listener: Mutex<Option<Listener>>,
    /// How many events of its subscriptions the source handled: what a
    /// replay waits on before it sends the next.
    #[cfg(test)]
    handled: tokio::sync::watch::Sender<usize>,
}

#[derive(Debug)]
struct State {
    status: RelayStatus,
    error: Option<String>,
    messages_received: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            status: RelayStatus::Stopped,
            error: None,
            messages_received: 0,
        }
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn status(&self) -> RelayStatus {
        self.state().status
    }

    pub(crate) fn error(&self) -> Option<String> {
        self.state().error.clone()
    }

    pub(crate) fn messages_received(&self) -> u64 {
        self.state().messages_received
    }

    /// Sets the status and its error, Python's `_set_status`: connected, the
    /// error is none. A change is told to a replay's listener.
    pub(crate) fn set_status(&self, status: RelayStatus, error: Option<String>) {
        let mut state = self.state();
        let changed = state.status != status;
        state.status = status;
        state.error = if status == RelayStatus::Connected {
            None
        } else {
            error
        };
        #[cfg(test)]
        let error = state.error.clone();
        drop(state);
        #[cfg(test)]
        if changed {
            let listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(listener) = listener.as_ref() {
                listener(status, error.as_deref());
            }
        }
        #[cfg(not(test))]
        let _ = changed;
    }

    /// Stopped, untold: Python's `BaseSourceProvider.stop`, which sets the
    /// status without telling the listener.
    pub(crate) fn stopped_untold(&self) {
        self.state().status = RelayStatus::Stopped;
    }

    /// A message handed on: Python's `_record_message`.
    pub(crate) fn record_message(&self) {
        self.state().messages_received += 1;
    }

    /// One more event of a subscription handled.
    #[cfg(test)]
    pub(crate) fn record_handled(&self) {
        self.handled.send_modify(|handled| *handled += 1);
    }

    /// Returns once `count` events of the source's subscriptions were
    /// handled.
    #[cfg(test)]
    pub(crate) async fn until_handled(&self, count: usize) {
        let mut handled = self.handled.subscribe();
        drop(handled.wait_for(|handled| *handled >= count).await);
    }

    /// Tells each change of the status to `listener` from now on.
    #[cfg(test)]
    pub(crate) fn listen(&self, listener: Listener) {
        *self.listener.lock().unwrap_or_else(PoisonError::into_inner) = Some(listener);
    }
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("state", &*self.state())
            .finish_non_exhaustive()
    }
}
