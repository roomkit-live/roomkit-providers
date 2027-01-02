//! Ask the other endpoint to place a call. The application owns the original leg.
use super::{Command, SipVoiceBackend};
use roomkit::{ChannelError, voice::VoiceSession};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::oneshot,
    time::{Instant, timeout_at},
};

/// Settings for one blind transfer.
#[derive(Clone, Copy, Debug)]
pub struct TransferOptions {
    /// Maximum wait for a final NOTIFY. Defaults to 30 seconds.
    pub timeout: Duration,
}

impl Default for TransferOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
        }
    }
}

pub(super) type Outcome = oneshot::Sender<Result<Option<u16>, ChannelError>>;

pub(super) struct Request {
    pub session: Arc<VoiceSession>,
    pub target: String,
    pub deadline: Instant,
    pub result: Outcome,
}

fn valid_target(uri: &str) -> bool {
    let Some(rest) = uri
        .strip_prefix("sip:")
        .or_else(|| uri.strip_prefix("sips:"))
    else {
        return false;
    };
    !rest.trim_matches('@').is_empty()
        && rest
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>' | b'?'))
}

impl SipVoiceBackend {
    /// Request a blind transfer on an established outgoing call, once per dialog.
    ///
    /// Authorize the destination before calling. Only a final 2xx status
    /// from NOTIFY confirms success. Disconnect the original leg yourself.
    /// Returns `None` if the call ends or the deadline elapses without a final
    /// notification, including when the peer refuses REFER itself.
    ///
    /// # Errors
    /// Rejects invalid targets or timeouts, inactive or inbound calls, repeated
    /// attempts, and signaling failures.
    pub async fn blind_transfer(
        &self,
        session: &VoiceSession,
        target: &str,
        options: TransferOptions,
    ) -> Result<Option<u16>, ChannelError> {
        let timeout = options.timeout;
        if !valid_target(target) || timeout.is_zero() {
            return Err("invalid transfer destination or timeout".into());
        }
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or("invalid transfer timeout")?;
        let call = self
            .rtp
            .call(session)
            .ok_or("transfer requires an active outbound call")?;
        let (result, rx) = oneshot::channel();
        let request = Request {
            session: Arc::clone(&call.session),
            target: target.to_owned(),
            deadline,
            result,
        };
        let commands = self.commands()?;
        let attempt = async {
            commands
                .send(Command::Transfer(request))
                .await
                .map_err(|_| "SIP backend is stopped")?;
            rx.await?
        };
        timeout_at(deadline, attempt).await.unwrap_or(Ok(None))
    }
}
