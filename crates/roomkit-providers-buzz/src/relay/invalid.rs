//! What the relay sent that websockets cannot read, and the close it fails
//! the connection with then, in its words: 1009 for a frame past the
//! limit, 1007 for a text that is no UTF-8, 1002 for a frame that breaks
//! the protocol.

use tokio_tungstenite::tungstenite::Error;
use tokio_tungstenite::tungstenite::error::{CapacityError, ProtocolError};

use super::closed::Close;

/// The close websockets fails the connection with on what tungstenite
/// failed to read; `None` where it fails it without one (the connection
/// lost, or no frame read).
pub(super) fn failing(error: &Error) -> Option<Close> {
    if let Error::Capacity(CapacityError::MessageTooLong { size, max_size }) = error {
        let reason = format!("frame with {size} bytes exceeds limit of {max_size} bytes");
        return Some(Close::new(1009, reason));
    }
    if let Error::Utf8(words) = error {
        return Some(Close::new(1007, undecoded(words).unwrap_or_default()));
    }
    let Error::Protocol(error) = error else {
        return None;
    };
    broken(error).map(|reason| Close::new(1002, reason))
}

/// websockets' words of the UTF-8 error tungstenite read, as Python's
/// `UnicodeDecodeError` says it: `{reason} at position {start}`.
///
/// tungstenite keeps std's words of a text it read whole: the index of
/// the first byte that is no UTF-8, and how many bytes the sequence
/// spans, or none where the text ends within a character. A sequence of
/// one byte is a byte that starts no character for Python, unless it
/// starts one its next byte breaks: tungstenite keeps no byte to tell, and
/// it is worded as the first. Of a text sent in fragments, tungstenite
/// keeps no index: `None`.
fn undecoded(words: &str) -> Option<String> {
    if let Some(index) = words.strip_prefix("incomplete utf-8 byte sequence from index ") {
        let index: usize = index.parse().ok()?;
        return Some(format!("unexpected end of data at position {index}"));
    }
    let sequence = words.strip_prefix("invalid utf-8 sequence of ")?;
    let (length, index) = sequence.split_once(" bytes from index ")?;
    let (length, index): (usize, usize) = (length.parse().ok()?, index.parse().ok()?);
    let reason = if length == 1 {
        "invalid start byte"
    } else {
        "invalid continuation byte"
    };
    Some(format!("{reason} at position {index}"))
}

/// websockets' words of a frame that breaks the protocol, where it fails
/// the connection on it.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the other errors are of the handshake, of a send, or of a connection lost: \
              websockets sends no close for them"
)]
const fn broken(error: &ProtocolError) -> Option<&'static str> {
    Some(match error {
        ProtocolError::InvalidOpcode(_)
        | ProtocolError::UnknownDataFrameType(_)
        | ProtocolError::UnknownControlFrameType(_) => "invalid opcode",
        ProtocolError::MaskedFrameFromServer => "incorrect masking",
        ProtocolError::NonZeroReservedBits => "reserved bits must be 0",
        ProtocolError::ControlFrameTooBig => "control frame too long",
        ProtocolError::FragmentedControlFrame => "fragmented control frame",
        ProtocolError::UnexpectedContinueFrame => "unexpected continuation frame",
        ProtocolError::ExpectedFragment(_) => "expected a continuation frame",
        ProtocolError::InvalidCloseSequence => "close frame too short",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use tokio_tungstenite::tungstenite::Error;
    use tokio_tungstenite::tungstenite::error::ProtocolError;

    use super::{Close, failing};

    fn utf8_error(bytes: &[u8]) -> Error {
        Error::Utf8(std::str::from_utf8(bytes).unwrap_err().to_string())
    }

    // Python 3.12's `UnicodeDecodeError` of the same bytes, as websockets
    // 17.4 closes with it.
    #[test]
    fn a_text_that_is_no_utf8_is_closed_on_in_python_s_words() {
        for (bytes, reason) in [
            (&b"\xff"[..], "invalid start byte at position 0"),
            (b"[\"a\xc0\x80", "invalid start byte at position 3"),
            (b"\xe2\x82(", "invalid continuation byte at position 0"),
            (
                b"ab\xf0\x9f\x98(",
                "invalid continuation byte at position 2",
            ),
            (b"caf\xe9", "unexpected end of data at position 3"),
        ] {
            let close = failing(&utf8_error(bytes));
            assert_eq!(close, Some(Close::new(1007, reason)), "{bytes:?}");
        }
        let fragmented = failing(&Error::Utf8("\u{fffd}".to_owned()));
        assert_eq!(fragmented, Some(Close::new(1007, "")));
    }

    #[test]
    fn a_frame_that_breaks_the_protocol_is_closed_on_in_websockets_words() {
        let broken = [
            (ProtocolError::InvalidOpcode(3), "invalid opcode"),
            (ProtocolError::MaskedFrameFromServer, "incorrect masking"),
            (ProtocolError::InvalidCloseSequence, "close frame too short"),
        ];
        for (error, reason) in broken {
            let close = failing(&Error::Protocol(error));
            assert_eq!(close, Some(Close::new(1002, reason)));
        }
        let lost = Error::Protocol(ProtocolError::ResetWithoutClosingHandshake);
        assert_eq!(failing(&lost), None);
        assert_eq!(failing(&Error::ConnectionClosed), None);
    }
}
