//! Map the SDK lifecycle and worker completion to stable, non-sensitive states.
use crate::{Group, GroupMetadata, Session};
use std::time::Instant;
use tokio::sync::watch;
use whatsapp_rust::{
    prelude::{ConflictKind, ProtocolTerminalReason},
    wacore::types::events::ConnectFailureReason,
};

pub(super) enum Status {
    Connecting,
    Qr(String, Instant),
    Ready(String),
    Contacts(Vec<(String, String)>),
    Groups(Vec<Group>),
    GroupMetadata(GroupMetadata),
    Dialing,
    Answered,
    Ended(&'static str),
    Unlinked,
    Locked,
    Replaced,
    Failed(&'static str),
    Closed,
}

impl Status {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Qr(_, expiry) if *expiry > Instant::now() => "qr",
            Self::Connecting | Self::Qr(..) => "connecting",
            Self::Ready(_) => "ready",
            Self::Contacts(_) => "contacts",
            Self::Groups(_) => "groups",
            Self::GroupMetadata(_) => "group_metadata",
            Self::Dialing => "dialing",
            Self::Answered => "answered",
            Self::Ended(_) => "ended",
            Self::Unlinked => "unlinked",
            Self::Locked => "locked",
            Self::Replaced => "replaced",
            Self::Failed(_) => "failed",
            Self::Closed => "closed",
        }
    }

    // Only these stages require a running worker. Keep this list exhaustive
    // so a new stage also defines how an unexpected exit is reported.
    fn interruption_code(&self) -> Option<&'static str> {
        match self {
            Self::Connecting | Self::Qr(..) => Some("connection_failed"),
            Self::Ready(_) => Some("session_lost"),
            Self::Dialing | Self::Answered => Some("call_disconnected"),
            Self::Contacts(_)
            | Self::Groups(_)
            | Self::GroupMetadata(_)
            | Self::Ended(_)
            | Self::Unlinked
            | Self::Locked
            | Self::Replaced
            | Self::Failed(_)
            | Self::Closed => None,
        }
    }
}

// LoggedOut events include locked accounts and unknown conflicts. Use the
// driver's terminal reason, which also survives a race with callback delivery.
pub(super) fn terminal_status(reason: ProtocolTerminalReason) -> Status {
    use ProtocolTerminalReason::{Conflict, ConnectFailure, StreamErrorCode};
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "Unknown SDK failures must never revoke a device"
    )]
    match reason {
        Conflict(ConflictKind::DeviceRemoved)
        | StreamErrorCode(401 | 516)
        | ConnectFailure(ConnectFailureReason::LoggedOut) => Status::Unlinked,
        Conflict(ConflictKind::Replaced) | StreamErrorCode(409) => Status::Replaced,
        ConnectFailure(ConnectFailureReason::AccountLocked | ConnectFailureReason::TempBanned) => {
            Status::Locked
        }
        _ => Status::Failed("connection_refused"),
    }
}

pub(super) fn finish(tx: &watch::Sender<Status>, result: Result<(), ()>) {
    tx.send_modify(|state| {
        if let Some(code) = state.interruption_code() {
            *state = if result.is_ok() {
                Status::Closed
            } else {
                Status::Failed(code)
            };
        } else if result.is_err()
            && matches!(
                state,
                Status::Contacts(_) | Status::Groups(_) | Status::GroupMetadata(_) | Status::Closed
            )
        {
            // Publish snapshots only when the worker completed successfully.
            *state = Status::Failed("worker_failed");
        }
    });
}

impl Session {
    /// Current operation state, including reconnects and expired QR codes.
    pub fn state(&self) -> &'static str {
        let status = self.status.borrow();
        if self.finished() {
            if status.interruption_code().is_some() {
                return "failed";
            }
        } else if let (Status::Ready(account), Some(text)) = (&*status, &self.text)
            && !text.ready(account)
        {
            return "reconnecting";
        }
        status.name()
    }

    /// Stable failure code without account or message data.
    pub fn failure(&self) -> Option<&'static str> {
        match &*self.status.borrow() {
            Status::Failed(code) => Some(code),
            Status::Unlinked => Some("unlinked"),
            Status::Locked => Some("locked"),
            Status::Replaced => Some("replaced"),
            Status::Connecting
            | Status::Qr(..)
            | Status::Ready(_)
            | Status::Contacts(_)
            | Status::Groups(_)
            | Status::GroupMetadata(_)
            | Status::Dialing
            | Status::Answered
            | Status::Ended(_)
            | Status::Closed => None,
        }
    }

    /// Payload of the current unexpired QR code. Treat it as a credential.
    pub fn qr(&self) -> Option<String> {
        if let Status::Qr(code, expiry) = &*self.status.borrow()
            && *expiry > Instant::now()
        {
            Some(code.clone())
        } else {
            None
        }
    }

    /// Phone number of the linked account once ready.
    pub fn account(&self) -> Option<String> {
        if let Status::Ready(phone) = &*self.status.borrow() {
            Some(phone.clone())
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    #[test]
    fn worker_completion_preserves_terminal_states_and_failure_codes() {
        for result in [Ok(()), Err(())] {
            for (status, name, code) in [
                (Status::Ended("sent"), "ended", None),
                (
                    Status::Failed("lookup_failed"),
                    "failed",
                    Some("lookup_failed"),
                ),
                (Status::Unlinked, "unlinked", Some("unlinked")),
                (Status::Locked, "locked", Some("locked")),
                (Status::Replaced, "replaced", Some("replaced")),
            ] {
                let (session, worker) = Session::channels(false, CancellationToken::new());
                worker.status.send_replace(status);
                finish(&worker.status, result);
                drop(worker);
                assert!(session.finished());
                assert_eq!(session.state(), name);
                assert_eq!(session.failure(), code);
                assert_eq!(session.hangup_status(), (name == "ended").then_some("sent"));
            }
        }
    }

    #[test]
    fn interrupted_sessions_report_which_stage_failed() {
        for (status, code) in [
            (Status::Connecting, "connection_failed"),
            (
                Status::Qr("secret".into(), Instant::now()),
                "connection_failed",
            ),
            (Status::Ready("account".into()), "session_lost"),
            (Status::Dialing, "call_disconnected"),
            (Status::Answered, "call_disconnected"),
        ] {
            let (session, worker) = Session::channels(false, CancellationToken::new());
            worker.status.send_replace(status);
            finish(&worker.status, Err(()));
            drop(worker);
            assert_eq!(session.state(), "failed");
            assert_eq!(session.failure(), Some(code));
        }
    }

    #[test]
    fn qr_expiry_and_worker_exit_invalidate_transient_states() {
        let (session, worker) = Session::channels(false, CancellationToken::new());
        let expires = Instant::now() + Duration::from_secs(60);
        worker
            .status
            .send_replace(Status::Qr("secret".into(), expires));
        assert_eq!(session.state(), "qr");
        assert_eq!(session.qr().as_deref(), Some("secret"));
        assert!(!format!("{session:?}").contains("secret"));
        worker
            .status
            .send_replace(Status::Qr("secret".into(), Instant::now()));
        assert_eq!(session.state(), "connecting");
        assert!(session.qr().is_none());
        worker.status.send_replace(Status::Ready("account".into()));
        assert_eq!(session.state(), "ready");
        // The worker disappeared without publishing a final result.
        drop(worker);
        assert_eq!(session.state(), "failed");
    }

    #[test]
    fn distinguish_revocation_from_conflicts_and_temporary_errors() {
        use ProtocolTerminalReason::{Conflict, ConnectFailure, StreamErrorCode};
        for reason in [
            Conflict(ConflictKind::DeviceRemoved),
            StreamErrorCode(401),
            StreamErrorCode(516),
            ConnectFailure(ConnectFailureReason::LoggedOut),
        ] {
            assert_eq!(terminal_status(reason).name(), "unlinked");
        }
        assert_eq!(
            terminal_status(Conflict(ConflictKind::Replaced)).name(),
            "replaced"
        );
        assert_eq!(terminal_status(StreamErrorCode(409)).name(), "replaced");
        assert_eq!(
            terminal_status(ConnectFailure(ConnectFailureReason::AccountLocked)).name(),
            "locked"
        );
        assert_eq!(
            terminal_status(ConnectFailure(ConnectFailureReason::TempBanned)).name(),
            "locked"
        );
        assert_eq!(terminal_status(StreamErrorCode(503)).name(), "failed");
    }
}
