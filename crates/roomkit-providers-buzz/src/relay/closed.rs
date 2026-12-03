//! websockets' words of a connection that is closed: what its
//! `ConnectionClosed` says, which a send on the connection raises once it
//! is closed, from the close frames it received and sent, and which came
//! first.

use std::fmt;

/// A close frame: its code and its reason. A frame that holds no code is
/// read as 1005, as websockets reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Close {
    pub(super) code: u16,
    pub(super) reason: String,
}

impl Close {
    pub(super) fn new(code: u16, reason: impl Into<String>) -> Self {
        Self {
            code,
            reason: reason.into(),
        }
    }
}

/// websockets' `str(Close)`: the code, its explanation, then the reason
/// where there is one.
impl fmt::Display for Close {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} ({})", self.code, explanation(self.code))?;
        if !self.reason.is_empty() {
            write!(formatter, " {}", self.reason)?;
        }
        Ok(())
    }
}

/// websockets' `CLOSE_CODE_EXPLANATIONS`, and its words of the registered
/// and private ranges.
fn explanation(code: u16) -> &'static str {
    match code {
        1000 => "OK",
        1001 => "going away",
        1002 => "protocol error",
        1003 => "unsupported data",
        1005 => "no status received [internal]",
        1006 => "abnormal closure [internal]",
        1007 => "invalid frame payload data",
        1008 => "policy violation",
        1009 => "message too big",
        1010 => "mandatory extension",
        1011 => "internal error",
        1012 => "service restart",
        1013 => "try again later",
        1014 => "bad gateway",
        1015 => "TLS handshake failure [internal]",
        3000..=3999 => "registered",
        4000..=4999 => "private use",
        _ => "unknown",
    }
}

/// The close frames of a connection, as websockets keeps them, and
/// whether the connection ended.
#[derive(Clone, Debug, Default)]
pub(super) struct Closes {
    received: Option<Close>,
    sent: Option<Close>,
    /// Whether the relay's close came first: the client's is its echo.
    received_then_sent: bool,
    /// Whether the connection ended, with a close or without one:
    /// websockets' state `CLOSED`.
    ended: bool,
}

impl Closes {
    /// The relay's close. Where the client sent none before, tungstenite
    /// echoes it, as websockets does.
    pub(super) fn received(&mut self, close: Close) {
        if self.received.is_some() {
            return;
        }
        if self.sent.is_none() {
            self.sent = Some(close.clone());
            self.received_then_sent = true;
        }
        self.received = Some(close);
    }

    /// The client's close, unless it sent one already.
    pub(super) fn sent(&mut self, close: Close) {
        self.sent.get_or_insert(close);
    }

    /// The connection ended: the relay's stream is over, with its close or
    /// without one (a reset, a FIN).
    pub(super) fn ended(&mut self) {
        self.ended = true;
    }

    /// websockets' words of a send on the connection, once it ended: it
    /// raises them before it writes anything.
    pub(super) fn refused(&self) -> Option<String> {
        self.ended.then(|| self.words())
    }

    /// websockets' `str(ConnectionClosed)`.
    pub(super) fn words(&self) -> String {
        match (&self.received, &self.sent) {
            (None, None) => "no close frame received or sent".to_owned(),
            (None, Some(sent)) => format!("sent {sent}; no close frame received"),
            (Some(received), None) => format!("received {received}; no close frame sent"),
            (Some(received), Some(sent)) if self.received_then_sent => {
                format!("received {received}; then sent {sent}")
            }
            (Some(received), Some(sent)) => format!("sent {sent}; then received {received}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Close, Closes};

    // websockets 17.4's words, of the same frames.
    #[test]
    fn a_closed_connection_is_worded_as_websockets_words_it() {
        let mut echoed = Closes::default();
        echoed.received(Close::new(1011, ""));
        let mut answered = Closes::default();
        answered.sent(Close::new(1000, ""));
        answered.received(Close::new(1000, ""));
        let mut unanswered = Closes::default();
        unanswered.sent(Close::new(1011, "keepalive ping timeout"));
        for (closes, words) in [
            (
                echoed,
                "received 1011 (internal error); then sent 1011 (internal error)",
            ),
            (answered, "sent 1000 (OK); then received 1000 (OK)"),
            (
                unanswered,
                "sent 1011 (internal error) keepalive ping timeout; no close frame received",
            ),
            (Closes::default(), "no close frame received or sent"),
        ] {
            assert_eq!(closes.words(), words);
        }
        let named = [
            (3001, "registered"),
            (4000, "private use"),
            (1004, "unknown"),
        ];
        for (code, explanation) in named {
            assert_eq!(
                Close::new(code, "").to_string(),
                format!("{code} ({explanation})")
            );
        }
    }
}
