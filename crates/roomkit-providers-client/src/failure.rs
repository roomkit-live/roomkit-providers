//! What a failed request reads as, on every provider: Python's
//! `provider_error` and its helpers.
//!
//! A failure is built as a [`Failure`], which keeps the provider's own
//! words apart from what a server, a reader or the contract said. It leaves
//! the provider through [`Exit::leave`], the one place the contract's error
//! is made: there what was said is cleaned of the configuration's secrets,
//! put on one line and bounded.
//!
//! The failures every provider words alike are built here: a request that
//! never left, a lost connection, a redirect, a body that does not read, an
//! error object in place of an answer. A provider words its own with
//! [`Failure::said`], from the pieces [`own`] and [`told`] make, and reads
//! the body of a refused request into a [`Stated`], which
//! [`Failure::refused`] words.

use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::io::ErrorKind;

use roomkit_ai::{ProviderError, is_context_overflow_message};
use roomkit_providers_http::{CertificateRefused, SseError, certificate_refused};
use serde_json::Value;

pub use self::exit::{Exit, MARK, SECRET_MIN, Secrets, carried, one_line};
pub use self::httpx::{Raised, httpx_raised};
pub use self::words::names_transient;

mod exit;
mod httpx;
mod json;
mod words;

/// The most characters of a failure's text, and of what it repeats of a
/// server's answer.
pub const MESSAGE_LIMIT: usize = 500;

/// The most characters of an error's type or code, or of a value a reader
/// refused, a failure's text carries.
pub const NAME_LIMIT: usize = 64;

/// The status an error object's type names, where a server wrote the
/// failure into its body rather than its status line (Python's
/// `_ERROR_TYPE_STATUS`).
const ERROR_TYPE_STATUS: [(&str, u16); 21] = [
    ("invalid_request_error", 400),
    ("authentication_error", 401),
    ("permission_error", 403),
    ("not_found_error", 404),
    ("request_too_large", 413),
    ("rate_limit_error", 429),
    ("rate_limit_exceeded", 429),
    ("api_error", 500),
    ("server_error", 500),
    ("internal_error", 500),
    ("service_unavailable", 503),
    ("timeout_error", 504),
    ("overloaded_error", 529),
    ("INVALID_ARGUMENT", 400),
    ("UNAUTHENTICATED", 401),
    ("PERMISSION_DENIED", 403),
    ("NOT_FOUND", 404),
    ("RESOURCE_EXHAUSTED", 429),
    ("INTERNAL", 500),
    ("UNAVAILABLE", 503),
    ("DEADLINE_EXCEEDED", 504),
];

/// A piece of a failure's text: the provider's own words ([`own`]), or what
/// a server or a reader said ([`told`]).
#[derive(Clone)]
pub struct Said(Piece);

#[derive(Clone)]
enum Piece {
    /// The provider's own words: never searched for a secret.
    Own(Cow<'static, str>),
    /// What a server or a reader said, and the most characters of it the
    /// text carries: cleaned when the failure leaves.
    Told(String, usize),
}

impl fmt::Debug for Said {
    /// Whose words it holds: never the words, which are not cleaned yet.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let whose = match self.0 {
            Piece::Own(_) => "own",
            Piece::Told(..) => "told",
        };
        f.debug_tuple("Said").field(&whose).finish()
    }
}

/// The provider's own words, which a failure carries as they are.
pub fn own(text: impl Into<Cow<'static, str>>) -> Said {
    Said(Piece::Own(text.into()))
}

/// What a server or a reader said, of which a failure carries `limit`
/// characters at most, cleaned of the configuration's secrets and put on
/// one line when it leaves.
pub fn told(text: impl Into<String>, limit: usize) -> Said {
    Said(Piece::Told(text.into(), limit))
}

/// What a request whose timeout ran out says, whoever's timeout it was.
const TIMED_OUT: &str = "Request timed out.";

/// How a failure was built.
#[derive(Clone)]
enum Built {
    /// By a provider, its text in pieces.
    Here {
        said: Vec<Said>,
        retryable: bool,
        status: Option<u16>,
        context_overflow: Option<bool>,
        before_request: bool,
        /// What the transport's failure was, for one.
        transport: Option<Transport>,
    },
    /// By the contract: its text is one piece.
    Elsewhere(ProviderError),
}

/// What a failed transport was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transport {
    /// Whether the request never left: the connection could not be made.
    pub unsent: bool,
    /// Whether no answer came in time: the connection, or a read of the
    /// answer, outlasted its timeout.
    pub timed_out: bool,
    /// How the answer's body was cut, where its head came and the
    /// transport failed while its body was read; `None` where it failed
    /// before the head.
    pub cut: Option<Cut>,
    /// The system's number of the error that failed the transport, where
    /// the error carries one: a connection reset by its peer
    /// (`ECONNRESET`), one refused (`ECONNREFUSED`).
    pub os_error: Option<i32>,
    /// Whether a request that never left lost a connection once made, while
    /// its TLS greeting was exchanged, through a proxy's tunnel too: reset by
    /// its peer, a write's pipe broken, or closed. A connection the system
    /// refused, and one never made, are not. A proxy that resets its
    /// connection before it answers the tunnel's `CONNECT` reads as one, and
    /// one that closes it does not: the client cannot tell that exchange
    /// from the greeting, where httpx can ([`httpx_raised`]).
    pub greeting_lost: bool,
}

/// How an answer's body was cut, by what its head declared of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    /// Its head declared its length (`content-length`): `received` of its
    /// `expected` bytes came.
    Length {
        /// The bytes of the body that came.
        received: u64,
        /// The bytes the head declared.
        expected: u64,
    },
    /// It came in chunks (`transfer-encoding: chunked`).
    Chunked,
    /// Its head declared neither: it ends with its connection.
    Unframed,
}

impl Cut {
    /// How the body of an answer whose head is `headers` was cut, once
    /// `received` of its bytes came.
    #[must_use]
    pub fn of(headers: &reqwest::header::HeaderMap, received: u64) -> Self {
        let declared = headers.get(reqwest::header::CONTENT_LENGTH);
        let declared = declared.and_then(|value| value.to_str().ok()?.trim().parse().ok());
        if let Some(expected) = declared {
            return Self::Length { received, expected };
        }
        let chunked = headers
            .get_all(reqwest::header::TRANSFER_ENCODING)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .any(|value| value.to_ascii_lowercase().contains("chunked"));
        if chunked {
            Self::Chunked
        } else {
            Self::Unframed
        }
    }
}

/// The I/O errors `error` is or carries, outermost first: an HTTP client
/// hands an I/O error on inside another, which does not name it as its
/// source.
fn io_errors_of<'e>(error: &'e (dyn Error + 'static)) -> Vec<&'e std::io::Error> {
    let mut found_io = Vec::new();
    let mut cause = Some(error);
    while let Some(found) = cause {
        let mut carried = Some(found);
        while let Some(io) = carried.and_then(|error| error.downcast_ref::<std::io::Error>()) {
            found_io.push(io);
            carried = io
                .get_ref()
                .map(|inner| -> &(dyn Error + 'static) { inner });
        }
        cause = found.source();
    }
    found_io
}

/// The system's number of the error `error` is or carries, where one does.
fn os_error_of(error: &(dyn Error + 'static)) -> Option<i32> {
    io_errors_of(error)
        .into_iter()
        .find_map(std::io::Error::raw_os_error)
}

/// Whether `error` is or carries an I/O error of a connection its peer
/// ended: reset, a write's pipe broken, or closed before what was read
/// was whole. None of them ends a TCP connect, which the system refuses.
fn peer_ended(error: &(dyn Error + 'static)) -> bool {
    io_errors_of(error).into_iter().any(|io| {
        matches!(
            io.kind(),
            ErrorKind::ConnectionReset | ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof
        )
    })
}

/// A failure inside a provider. It becomes the contract's error only where
/// it leaves ([`Exit::leave`]).
#[derive(Clone)]
pub struct Failure(Built);

impl fmt::Debug for Failure {
    /// Where it was built: never what it says, which is not cleaned yet.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let built = match self.0 {
            Built::Here { .. } => "here",
            Built::Elsewhere(_) => "elsewhere",
        };
        f.debug_tuple("Failure").field(&built).finish()
    }
}

impl From<ProviderError> for Failure {
    /// A failure the contract built: of a request it refuses, or of an
    /// answer it checked.
    fn from(error: ProviderError) -> Self {
        Self(Built::Elsewhere(error))
    }
}

/// What the body of a refused request states of its failure, as its
/// provider reads it: what [`Failure::refused`] words.
#[derive(Clone, Default)]
pub struct Stated {
    /// The error's type.
    pub kind: Option<String>,
    /// The error's code.
    pub code: Option<String>,
    /// The error's message: `None` leaves the status's reason in its place.
    pub message: Option<String>,
    /// Whether the body names an overflow of the model's context otherwise
    /// than in words, by a code of the provider's.
    pub overflow: bool,
}

impl fmt::Debug for Stated {
    /// Which members the body states: never what they say, which is not
    /// cleaned yet.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stated")
            .field("kind", &self.kind.is_some())
            .field("code", &self.code.is_some())
            .field("message", &self.message.is_some())
            .field("overflow", &self.overflow)
            .finish()
    }
}

impl Failure {
    /// A failure in a provider's own wording: the pieces of its text,
    /// whether a new request may succeed, and the status it carries.
    #[must_use]
    pub fn said(said: Vec<Said>, retryable: bool, status: Option<u16>) -> Self {
        Self(Built::Here {
            said,
            retryable,
            status,
            context_overflow: None,
            before_request: false,
            transport: None,
        })
    }

    /// The failure, saying that the request overflowed the model's context.
    /// One the contract built is left as it is.
    #[must_use]
    pub fn overflowing(mut self) -> Self {
        if let Built::Here {
            context_overflow, ..
        } = &mut self.0
        {
            *context_overflow = Some(true);
        }
        self
    }

    /// The failure with the mark where it quotes a server or a reader: what
    /// leaves of it where no secret is known to clean a quote of. One the
    /// contract built is left as it is.
    fn in_its_own_words(&self) -> Self {
        let mut own_alone = self.clone();
        if let Built::Here { said, .. } = &mut own_alone.0 {
            for piece in said.iter_mut() {
                if matches!(piece.0, Piece::Told(..)) {
                    *piece = own(MARK);
                }
            }
        }
        own_alone
    }

    /// A failure before any request, final: `said`, the provider's own
    /// words.
    pub fn before_request(said: impl Into<Cow<'static, str>>) -> Self {
        Self(Built::Here {
            said: vec![own(said)],
            retryable: false,
            status: None,
            context_overflow: None,
            before_request: true,
            transport: None,
        })
    }

    /// The failure of a host's source that gave no token: final, nothing
    /// was sent, in the source's own words, which hold no secret.
    pub(crate) fn credential(error: crate::TokenError) -> Self {
        Self::before_request(error.to_string())
    }

    /// The failure of a request that could not be written as JSON: final,
    /// and nothing was sent.
    #[must_use]
    pub fn unwritten() -> Self {
        Self::before_request("the request could not be written as JSON")
    }

    /// The failure of a provider that cannot be built: before any request,
    /// final.
    #[must_use]
    pub fn unbuilt(reason: &'static str) -> Self {
        Self::before_request(format!("the provider cannot be built: {reason}"))
    }

    /// The failure of an answer whose status is no success, retried when
    /// the status is transient: `the provider answered HTTP 401 (type,
    /// code): message`. Of the `body` it carries what `stated` holds, what
    /// the provider read of an error object in it, and nothing else: where
    /// no message is stated, the text is the status's reason. Whether the
    /// request overflowed the model's context is read from the whole body,
    /// echoed or not: the code `stated` says names one, or the words.
    #[must_use]
    pub fn refused(status: u16, body: &[u8], stated: Stated) -> Self {
        let mut said = vec![own(format!("the provider answered HTTP {status}"))];
        let name = |name: String| told(name, NAME_LIMIT);
        match (stated.kind, stated.code) {
            (Some(kind), Some(code)) => {
                said.extend([own(" ("), name(kind), own(", "), name(code), own(")")]);
            }
            (Some(named), None) | (None, Some(named)) => {
                said.extend([own(" ("), name(named), own(")")]);
            }
            (None, None) => {}
        }
        said.push(own(": "));
        let reason = || {
            let status = reqwest::StatusCode::from_u16(status).ok()?;
            status.canonical_reason()
        };
        said.push(match stated.message {
            Some(message) => told(message, MESSAGE_LIMIT),
            None => own(reason().unwrap_or("no message")),
        });
        let failure = Self::said(said, retryable_status(status), Some(status));
        // Everything the server said is read for an overflow, not only
        // what is echoed.
        let by_words = is_context_overflow_message(&String::from_utf8_lossy(body));
        if stated.overflow || by_words {
            failure.overflowing()
        } else {
            failure
        }
    }

    /// The failure of an answer that is a redirect, final: a redirect is
    /// not followed.
    #[must_use]
    pub fn redirect(status: u16) -> Self {
        let said =
            format!("the endpoint answered with a redirect ({status}), which is not followed");
        Self::said(vec![own(said)], false, Some(status))
    }

    /// The failure of an error a server wrote inside its stream, in place
    /// of an event: the status the error names decides whether it is
    /// retried, else its words (Python's `provider_error`). Its text is
    /// the error's own message, or `unworded`, the words of Python's client
    /// for an error that brings none.
    #[must_use]
    pub fn stream_error(error: &Value, unworded: &'static str) -> Self {
        let message = error.get("message").and_then(Value::as_str);
        let message = message.filter(|message| !message.is_empty());
        let status = described_status(error);
        let words = message.unwrap_or(unworded);
        let retryable = status.map_or_else(|| names_transient(words), retryable_status);
        let said = match message {
            Some(message) => told(message, MESSAGE_LIMIT),
            None => own(unworded),
        };
        Self::said(vec![said], retryable, status)
    }

    /// The failure of a streamed answer that ended without one event (a
    /// page, a whole JSON body, an end mark alone): final (Python's
    /// `nonempty_stream`).
    #[must_use]
    pub fn no_event() -> Self {
        let said = "The provider's stream carried no event: its body could not be read";
        Self::said(vec![own(said)], false, None)
    }

    /// The failure of a streamed answer past what a provider reads of one,
    /// or that is no stream of events: final, in the reader's words, which
    /// repeat nothing of the answer.
    #[must_use]
    pub fn stream_unread(error: &SseError) -> Self {
        Self::said(vec![own(error.to_string())], false, None)
    }

    /// The failure of a request that got no answer, or whose answer was
    /// lost while it was read: worth a retry. One whose connection ended on
    /// a certificate the client refused says so, and is typed alike, as
    /// Python's client types it: a connection that failed. So is one a
    /// proxy refused to carry. The words are the provider's own: nothing
    /// of the error is repeated, which names the URL asked.
    #[must_use]
    pub fn transport(error: &reqwest::Error) -> Self {
        Self::transport_cut(error, None)
    }

    /// The failure of an answer whose head came and whose body was lost
    /// while it was read, `cut` telling how: as
    /// [`transport`](Self::transport) says it.
    #[must_use]
    pub fn body_cut(error: &reqwest::Error, cut: Cut) -> Self {
        Self::transport_cut(error, Some(cut))
    }

    fn transport_cut(error: &reqwest::Error, cut: Option<Cut>) -> Self {
        let said = if error.is_timeout() {
            TIMED_OUT
        } else {
            match certificate_refused(error) {
                Some(CertificateRefused::Untrusted) => "the provider's certificate is not trusted",
                Some(CertificateRefused::OtherName) => {
                    "the provider's certificate is not for its host name"
                }
                Some(CertificateRefused::OutOfDate) => {
                    "the provider's certificate has expired, or is not valid yet"
                }
                None => "the connection to the provider failed",
            }
        };
        let mut failure = Self::said(vec![own(said)], true, None);
        if let Built::Here { transport, .. } = &mut failure.0 {
            let unsent = error.is_connect();
            *transport = Some(Transport {
                unsent,
                timed_out: error.is_timeout(),
                cut,
                os_error: os_error_of(error),
                greeting_lost: unsent && !error.is_timeout() && peer_ended(error),
            });
        }
        failure
    }

    /// Preserve the billing boundary without disclosing a host exception.
    pub(crate) fn host_transport(unsent: bool) -> Self {
        Self::of_the_host("HTTP transport failed", unsent, false)
    }

    /// The failure of a host transport's timeout: the default client's own.
    pub(crate) fn host_timeout(unsent: bool) -> Self {
        Self::of_the_host(TIMED_OUT, unsent, true)
    }

    fn of_the_host(said: &'static str, unsent: bool, timed_out: bool) -> Self {
        let mut failure = Self::said(vec![own(said)], true, None);
        if let Built::Here { transport, .. } = &mut failure.0 {
            *transport = Some(Transport {
                unsent,
                timed_out,
                cut: None,
                os_error: None,
                greeting_lost: false,
            });
        }
        failure
    }

    /// What the failure of the transport was, for one: an image provider
    /// tells a request that never left, which the vendor did not run, from
    /// one lost once sent, which it may have run and billed (RFC §25.2).
    #[must_use]
    pub fn transport_of(&self) -> Option<Transport> {
        match &self.0 {
            Built::Here { transport, .. } => *transport,
            Built::Elsewhere(_) => None,
        }
    }

    /// The failure of an answer that says it is JSON and does not read as
    /// JSON, or of a member the reader refuses: final, in the reader's
    /// words, which may quote the answer.
    #[must_use]
    pub fn malformed(error: &serde_json::Error) -> Self {
        Self::said(vec![told(error.to_string(), MESSAGE_LIMIT)], false, None)
    }

    /// The failure of an answer whose body is not the provider's format:
    /// final (Python's `unreadable_response`). `what` says why, in the
    /// provider's own words.
    pub fn unreadable(what: impl Into<Cow<'static, str>>) -> Self {
        let said = "The provider answered with a body it could not read: ";
        Self::said(vec![own(said), own(what)], false, None)
    }

    /// As [`unreadable`](Self::unreadable), naming the `value` the server
    /// wrote that does not read.
    #[must_use]
    pub fn unreadable_value(what: &'static str, value: String) -> Self {
        let said = "The provider answered with a body it could not read: ";
        let value = told(value, NAME_LIMIT);
        Self::said(vec![own(said), own(what), own(": "), value], false, None)
    }

    /// The failure an error object a server answered with in place of a
    /// response describes (a gateway's 200 carrying an error): retried when
    /// the status it names is transient (Python's `error_body_failure`).
    /// Its text is the object's message, or the object itself, as JSON,
    /// when it brings none.
    #[must_use]
    pub fn error_object(body: &Value) -> Self {
        let status = described_status(body);
        let mut objects = error_objects(body, 3).into_iter();
        let message = objects
            .find_map(|object| object.get("message").and_then(Value::as_str))
            .map_or_else(|| text_of(body), str::to_owned);
        let said = told(message, MESSAGE_LIMIT);
        Self::said(vec![said], status.is_some_and(retryable_status), status)
    }
}

/// `body` past the byte order mark it may start with, which Python's JSON
/// reader takes before a document.
#[must_use]
pub fn past_mark(body: &[u8]) -> &[u8] {
    body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body)
}

/// A value as a message carries it: a text as it is, anything else as JSON.
fn text_of(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// Whether a failed request is retried on `status`, on every provider (RFC
/// §6.7): a timeout, a conflict, a rate limit and any server error.
#[must_use]
pub fn retryable_status(status: u16) -> bool {
    matches!(status, 408 | 409 | 429) || (500..600).contains(&status)
}

/// The error objects of a body: what it nests under `error` or `data`,
/// innermost first, then the body itself (Python's `_error_objects`).
fn error_objects(body: &Value, depth: u8) -> Vec<&Value> {
    if depth == 0 || !body.is_object() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for key in ["error", "data"] {
        if let Some(nested) = body.get(key) {
            found.extend(error_objects(nested, depth - 1));
        }
    }
    found.push(body);
    found
}

/// The status an error body describes: its `code`, `type` or `status`,
/// read on the innermost error object first (Python's `_described_status`).
#[must_use]
pub fn described_status(body: &Value) -> Option<u16> {
    let parsed;
    let body = match body.as_str() {
        Some(text) => {
            parsed = serde_json::from_str::<Value>(text).ok()?;
            &parsed
        }
        None => body,
    };
    let objects = error_objects(body, 3).into_iter();
    let named = objects.flat_map(|object| ["code", "type", "status"].map(|key| object.get(key)));
    named.flatten().find_map(status_in)
}

/// `value` as an HTTP error status, if it is one: the number, its digits,
/// or the name of an error's type.
fn status_in(value: &Value) -> Option<u16> {
    let error = |status: u64| {
        u16::try_from(status)
            .ok()
            .filter(|s| (400..600).contains(s))
    };
    match value {
        Value::Number(number) => number.as_u64().and_then(error),
        Value::String(text) if text.bytes().all(|byte| byte.is_ascii_digit()) => {
            text.parse().ok().and_then(error)
        }
        Value::String(text) => ERROR_TYPE_STATUS
            .iter()
            .find(|(name, _)| name == text)
            .map(|(_, status)| *status),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

#[cfg(test)]
mod tests;
