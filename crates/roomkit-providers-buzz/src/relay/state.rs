//! Where a relay source stands: Python's `BaseSourceProvider` status, its
//! error and its count of messages.

#[cfg(any(test, feature = "replay"))]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// A status set, and the error the source holds with it.
pub(crate) struct Set(pub(crate) Option<String>);

/// A source's status, shared by its handle and its task.
#[derive(Default)]
pub(crate) struct Shared {
    state: Mutex<State>,
    /// Whether the owner's commands are handed on: Python's
    /// `on_owner_command`, which a host may set while the source runs.
    owner_commands: AtomicBool,
    #[cfg(test)]
    listener: Mutex<Option<Listener>>,
    /// How many events of its subscriptions the source handled: what a
    /// replay waits on before it sends the next.
    #[cfg(any(test, feature = "replay"))]
    handled: tokio::sync::watch::Sender<usize>,
    /// How many statuses the source handed on: what a replay waits for its
    /// host to have told before it stops the source.
    #[cfg(any(test, feature = "replay"))]
    statuses: AtomicUsize,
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
    /// error is none. A change is told to a replay's listener. The error it
    /// holds then.
    pub(crate) fn set_status(&self, status: RelayStatus, error: Option<String>) -> Option<String> {
        let set = self.set_status_while(|| true, status, error);
        set.and_then(|set| set.0)
    }

    /// Sets the status as [`set_status`](Self::set_status) does, where
    /// `running` still holds once the status is locked: a source whose stop
    /// is asked, then its status set [`stopped_untold`](Self::stopped_untold),
    /// says no more, whatever the stop races with. Whether the status was
    /// set.
    pub(crate) fn set_status_while(
        &self,
        running: impl FnOnce() -> bool,
        status: RelayStatus,
        error: Option<String>,
    ) -> Option<Set> {
        let mut state = self.state();
        if !running() {
            return None;
        }
        let changed = state.status != status;
        state.status = status;
        state.error = if status == RelayStatus::Connected {
            None
        } else {
            error
        };
        let error = state.error.clone();
        drop(state);
        if changed {
            self.told(status, error.as_deref());
        }
        Some(Set(error))
    }

    /// Tells a replay's listener of a change of the status.
    #[cfg(test)]
    fn told(&self, status: RelayStatus, error: Option<&str>) {
        let listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(listener) = listener.as_ref() {
            listener(status, error);
        }
    }

    /// A source's status changes are told to no one but a replay's
    /// listener.
    #[cfg(not(test))]
    #[expect(
        clippy::unused_self,
        reason = "a replay's listener is told; a host has none"
    )]
    const fn told(&self, _: RelayStatus, _: Option<&str>) {}

    /// Stopped, untold: Python's `BaseSourceProvider.stop`, which sets the
    /// status alone, without telling the listener. The error stays until
    /// the source's task ends ([`ended_untold`](Self::ended_untold)): a
    /// source that ended by itself keeps the error it ended with.
    pub(crate) fn stopped_untold(&self) {
        self.state().status = RelayStatus::Stopped;
    }

    /// Stopped, untold, its error none: the end of Python's `start()` once
    /// a stop was asked, which sets the status again, unchanged.
    pub(crate) fn ended_untold(&self) {
        let mut state = self.state();
        state.status = RelayStatus::Stopped;
        state.error = None;
    }

    /// A message handed on: Python's `_record_message`.
    pub(crate) fn record_message(&self) {
        self.state().messages_received += 1;
    }

    /// Whether the owner's commands are handed on.
    pub(crate) fn owner_commands(&self) -> bool {
        self.owner_commands.load(Ordering::SeqCst)
    }

    /// Hands the owner's commands on from now on, or no more.
    pub(crate) fn hand_owner_commands(&self, handed: bool) {
        self.owner_commands.store(handed, Ordering::SeqCst);
    }

    /// One more event of a subscription handled.
    #[cfg(any(test, feature = "replay"))]
    pub(crate) fn record_handled(&self) {
        self.handled.send_modify(|handled| *handled += 1);
    }

    /// One more status handed on.
    #[cfg(any(test, feature = "replay"))]
    pub(crate) fn record_status_handed(&self) {
        self.statuses.fetch_add(1, Ordering::SeqCst);
    }

    /// How many statuses the source handed on.
    #[cfg(any(test, feature = "replay"))]
    pub(crate) fn statuses_handed(&self) -> usize {
        self.statuses.load(Ordering::SeqCst)
    }

    /// Returns once `count` events of the source's subscriptions were
    /// handled.
    #[cfg(any(test, feature = "replay"))]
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
