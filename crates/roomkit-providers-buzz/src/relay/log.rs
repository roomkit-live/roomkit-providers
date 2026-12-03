//! The lines Python's source logs of what happens to it beside its
//! statuses: traced here, and handed on to a binding, which logs them in
//! Python's words.

use roomkit_core::model::ChannelId;
use serde::Serialize;
use tokio::sync::mpsc;

use super::connection::TIMED_OUT;
use crate::BuzzEvent;

/// A line Python's source logs, with what its words name: handed on
/// ([`BuzzEvent::Logged`]) by a source built
/// [`with_logs`](crate::BuzzRelay::with_logs), in its order among the
/// events. The words are the binding's to write: the source traces each
/// line in its own.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "name", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BuzzLog {
    /// The owner's commands are obeyed from this start: the owner's public
    /// key, its first 8 hex digits.
    OwnerCommandsArmed {
        /// The owner, its first 8 hex digits.
        owner: String,
    },
    /// The owner's command, consumed.
    OwnerCommand {
        /// The command, without its `!`.
        command: String,
        /// The owner, its first 8 hex digits.
        owner: String,
    },
    /// The owner's command, issued before this start, dropped.
    StaleOwnerCommand {
        /// The command, without its `!`.
        command: String,
    },
    /// The relay closed with 1012: it restarts, and the source connects
    /// again at once, with no error.
    RelayRestarting,
    /// The join failed.
    AutoJoinFailed {
        /// The words of what failed, as Python's `str()` writes them
        /// ([`str_of`]).
        error: String,
    },
    /// The relay did not accept the join.
    AutoJoinNotAccepted {
        /// The relay's words, as Python's `str()` writes them.
        message: String,
    },
    /// An event whose id or signature does not verify, dropped.
    EventNotVerified {
        /// The event's id, its first 16 characters.
        id: String,
    },
    /// The presence heartbeat could not be published; the next beat tries
    /// again.
    PresenceFailed {
        /// The words of what failed, as Python's `str()` writes them
        /// ([`str_of`]).
        error: String,
    },
}

/// What Python's `str()` writes of the exception a failure's `words` name,
/// which Python's source logs: nothing for buzzkit's `TimeoutError`, whose
/// words name its type where it says nothing.
pub(crate) fn str_of(words: String) -> String {
    if words == TIMED_OUT {
        String::new()
    } else {
        words
    }
}

/// Where a started source's lines go: traced, and handed on where its
/// binding logs them.
#[derive(Clone, Debug)]
pub(crate) struct Lines {
    /// The source's channel: what a trace names.
    pub(crate) channel: ChannelId,
    /// The events a line is handed on with, where the binding logs them.
    pub(crate) handed: Option<mpsc::UnboundedSender<BuzzEvent>>,
}

impl Lines {
    /// Traces `line`, and hands it on where the binding logs it.
    pub(crate) fn log(&self, line: BuzzLog) {
        self.trace(&line);
        if let Some(handed) = &self.handed {
            drop(handed.send(BuzzEvent::Logged(line)));
        }
    }

    fn trace(&self, line: &BuzzLog) {
        let channel = &self.channel;
        match line {
            BuzzLog::OwnerCommandsArmed { owner } => {
                tracing::info!(%channel, owner, "Buzz owner commands armed");
            }
            BuzzLog::OwnerCommand { command, owner } => {
                tracing::info!(%channel, command, owner, "Buzz owner command");
            }
            BuzzLog::StaleOwnerCommand { command } => {
                tracing::info!(%channel, command, "Ignoring stale owner command, issued before this start");
            }
            BuzzLog::RelayRestarting => {
                tracing::info!(%channel, "Buzz relay restarting (close code 1012), reconnecting");
            }
            BuzzLog::AutoJoinFailed { error } => {
                tracing::warn!(%channel, %error, "Buzz auto-join failed");
            }
            BuzzLog::AutoJoinNotAccepted { message } => {
                tracing::info!(%channel, %message, "Buzz auto-join not accepted");
            }
            BuzzLog::EventNotVerified { id } => {
                tracing::warn!(%channel, event = %id, "Buzz event does not verify, dropped");
            }
            BuzzLog::PresenceFailed { error } => {
                tracing::warn!(%channel, %error, "Buzz presence publish failed (retrying next beat)");
            }
        }
    }
}
