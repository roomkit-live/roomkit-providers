//! What httpx raises for a request whose transport failed, as Python's
//! providers write it: the name of its class, and its words, `str()` of it.
//! httpx2 2.17.1 and httpx 0.28 raise alike over a real connection: both
//! read HTTP/1.1 through h11 over anyio (probe of RMK-2469).
//!
//! A [`Transport`] tells what the client saw, not what the system's
//! resolver, OpenSSL or a proxy wrote. A connection that could not be made
//! with no error the system numbers (a name that does not resolve, a
//! certificate refused, a proxy that refused to carry the request) is a
//! `ConnectError` whose words are not told here: Python writes the
//! resolver's (`[Errno -3] Temporary failure in name resolution`),
//! OpenSSL's (`[SSL: CERTIFICATE_VERIFY_FAILED] …`) or the proxy's, which
//! httpx raises as a `ProxyError`. Nor is a head h11 could not parse told
//! from one never sent: it reads as `Server disconnected without sending
//! a response.`, where h11 writes its parser's words (`illegal status
//! line: bytearray(b'…')`). Those are differences of words kept.

use super::{Cut, Transport};

/// What httpx raises: the name of its class, and its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raised {
    /// The name of the exception's class: `ConnectError`, `ReadError`,
    /// `RemoteProtocolError`, `ConnectTimeout`, `ReadTimeout`.
    pub class: &'static str,
    /// `str()` of it, empty for one raised with none (a timeout, a reset);
    /// `None` where its words are not the client's to tell (see the
    /// module's doc).
    pub words: Option<String>,
}

/// The start of h11's words of a body its connection ended before its end.
const PEER_CLOSED: &str = "peer closed connection without sending complete message body";

/// What httpx raises for a request whose transport failed as `transport`
/// says: a connection the system refused (`ConnectError`, anyio's `All
/// connection attempts failed`), an error the system numbers once it was
/// made, a reset (`ReadError`, with no words, a write's included), a
/// connection closed before the answer's head or while its body was read
/// (`RemoteProtocolError`, h11's words of how its head framed it), or one
/// that timed out (`ConnectTimeout`, `ReadTimeout`, with no words).
#[must_use]
pub fn httpx_raised(transport: Transport) -> Raised {
    let Transport {
        unsent,
        timed_out,
        cut,
        os_error,
    } = transport;
    let (class, words) = match (timed_out, unsent, os_error) {
        (true, true, _) => ("ConnectTimeout", Some(String::new())),
        (true, false, _) => ("ReadTimeout", Some(String::new())),
        (false, true, Some(_)) => {
            let words = "All connection attempts failed".to_owned();
            ("ConnectError", Some(words))
        }
        (false, true, None) => ("ConnectError", None),
        (false, false, Some(_)) => ("ReadError", Some(String::new())),
        (false, false, None) => ("RemoteProtocolError", Some(closed_words(cut))),
    };
    Raised { class, words }
}

/// h11's words of a connection its peer closed, with no error, once the
/// request was sent: before the answer's head, or while its body, framed
/// as `cut` says, was read. A body its head did not frame ends whole when
/// its connection closes: one the client still fails reads as a connection
/// closed before its head.
fn closed_words(cut: Option<Cut>) -> String {
    match cut {
        Some(Cut::Length { received, expected }) => {
            format!("{PEER_CLOSED} (received {received} bytes, expected {expected})")
        }
        Some(Cut::Chunked) => format!("{PEER_CLOSED} (incomplete chunked read)"),
        Some(Cut::Unframed) | None => "Server disconnected without sending a response.".to_owned(),
    }
}
