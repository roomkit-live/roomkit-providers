//! Map HTTP refusals and transport errors to the failures reported by discord.py.

use reqwest::StatusCode;
use roomkit_providers_client::delivery::python_str;
use roomkit_providers_client::{Cut, Failure, Transport};
use serde_json::{Map, Value};

use super::Data;

/// What discord.py raises of a request.
#[derive(Debug)]
pub(crate) enum Raised {
    /// Discord refused it: `HTTPException`, and its kinds.
    Refused(Refusal),
    /// It got no answer: what aiohttp raises.
    Unanswered(Unanswered),
    /// Its answer is one discord.py cannot read: a 429 from Discord's edge
    /// that names no `retry_after`, whose `KeyError` leaves `send`.
    Unread(Failure),
}

/// A request that got no answer: the client's failure, and aiohttp's words
/// of it, `str(exc)`, with the name of its class.
#[derive(Debug)]
pub(crate) struct Unanswered {
    /// The client's failure, in its own words: what a reaction raises.
    pub(crate) failure: Failure,
    /// aiohttp's words: `""` for its `TimeoutError`, which has none.
    pub(crate) said: String,
    /// The name of aiohttp's class of it.
    class: &'static str,
}

impl Unanswered {
    /// What aiohttp raises of a request to `url` the client failed as
    /// `failure` says, in its words where the client tells the failure
    /// apart: a request that outlasted the session's timeout, its
    /// `TimeoutError`; a connection that outlasted its own,
    /// `ConnectionTimeoutError`; a connection lost before the head of the
    /// answer, `ServerDisconnectedError`, or reset, `ClientOSError`; a body
    /// cut after the head, `ClientPayloadError`. A connection that could
    /// not be made is aiohttp's `ClientConnectorError`, whose words name
    /// the address it connected to and the system's reason, which the
    /// client does not tell: it is said in the client's words, `own`, as a
    /// request that could not be written is, and a body cut by an error of
    /// the system (a reset), whose words aiohttp joins to the cut's. Those
    /// are differences of words kept, the error's text being diagnostic and
    /// no contract (HITL 1e431160): the requests sent are the same.
    pub(super) fn of(failure: Failure, url: &reqwest::Url, own: String) -> Self {
        let (said, class) = aiohttp_words(failure.transport_of(), url, own);
        Self {
            failure,
            said,
            class,
        }
    }

    /// What a failed send says of it, Python's `_error_text`: its words, or
    /// the name of its class where it has none.
    pub(crate) fn error(&self) -> &str {
        if self.said.is_empty() {
            self.class
        } else {
            &self.said
        }
    }
}

/// aiohttp's words of a request to `url` that failed as `transport` says,
/// and the name of its class: see [`Unanswered::of`].
pub(super) fn aiohttp_words(
    transport: Option<Transport>,
    url: &reqwest::Url,
    own: String,
) -> (String, &'static str) {
    let Some(Transport {
        unsent,
        timed_out,
        cut,
        os_error,
        greeting_lost: _,
    }) = transport
    else {
        return (own, "ClientError");
    };
    match (unsent, timed_out) {
        (false, true) => return (String::new(), "TimeoutError"),
        (true, true) => {
            let said = format!("Connection timeout to host {url}");
            return (said, "ConnectionTimeoutError");
        }
        (true, false) => return (own, "ClientConnectorError"),
        (false, false) => {}
    }
    match (cut, os_error) {
        (Some(cut), None) => (payload_words(cut).unwrap_or(own), "ClientPayloadError"),
        // aiohttp joins the system's words to the cut's: a difference of
        // words kept, as for a connection that cannot be made.
        (Some(_), Some(_)) => (own, "ClientPayloadError"),
        (None, Some(code)) => (os_words(code), "ClientOSError"),
        (None, None) => ("Server disconnected".to_owned(), "ServerDisconnectedError"),
    }
}

/// aiohttp's words of a body cut as `cut` says, its connection closed with
/// no error: the `ClientPayloadError` of its parser's `ContentLengthError`
/// or `TransferEncodingError`. `None` for a body its head did not frame,
/// which a closed connection ends whole.
fn payload_words(cut: Cut) -> Option<String> {
    let parsed = match cut {
        Cut::Length { received, expected } => format!(
            "<ContentLengthError: 400, message='Not enough data to satisfy content length header \
             (received {received} of {expected} bytes).'>"
        ),
        Cut::Chunked => "<TransferEncodingError: 400, message='Not enough data to satisfy \
                         transfer length header.'>"
            .to_owned(),
        Cut::Unframed => return None,
    };
    Some(format!("Response payload is not completed: {parsed}"))
}

/// Python's words of the system's error `code`, `str()` of its `OSError`,
/// which aiohttp's `ClientOSError` is: `[Errno 104] Connection reset by
/// peer`. The system's text is the one Rust's I/O error writes before the
/// number it adds.
pub(crate) fn os_words(code: i32) -> String {
    let written = std::io::Error::from_raw_os_error(code).to_string();
    let added = format!(" (os error {code})");
    let text = written.strip_suffix(&added).unwrap_or(&written);
    format!("[Errno {code}] {text}")
}

/// Whether aiohttp sends a request that failed as `failure` says once
/// more, where its method is idempotent: a connection lost, or reset, once
/// the request was sent and before the head of its answer came. Not a
/// connection that could not be made, nor a request that timed out, nor
/// an answer whose body was cut, which aiohttp reads past its tries.
pub(super) fn sent_again(failure: &Failure) -> bool {
    failure.transport_of().is_some_and(|transport| {
        !transport.unsent && !transport.timed_out && transport.cut.is_none()
    })
}

/// A refusal: its status, and discord.py's words of it, `str(exc)`.
#[derive(Debug)]
pub(crate) struct Refusal {
    pub(crate) status: u16,
    pub(crate) said: String,
}

impl Refusal {
    /// discord.py's `NotFound` or `Forbidden`.
    pub(crate) fn is_not_found_or_forbidden(&self) -> bool {
        matches!(self.status, 403 | 404)
    }

    /// `HTTPException`'s words of an answer of `status` and `data`:
    /// `{status} {reason} (error code: {code}): {text}`.
    pub(super) fn of(status: u16, data: &Data) -> Self {
        let reason = StatusCode::from_u16(status).ok();
        let reason = reason
            .and_then(|status| status.canonical_reason())
            .unwrap_or("");
        let (code, text) = match data {
            Data::Json(Value::Object(members)) => {
                let code = members
                    .get("code")
                    .map_or_else(|| "0".to_owned(), python_str);
                (code, text_of(members))
            }
            Data::Json(other) if truthy(other) => ("0".to_owned(), python_str(other)),
            Data::Json(_) => ("0".to_owned(), String::new()),
            Data::Text(text) => ("0".to_owned(), text.clone()),
        };
        let mut said = format!("{status} {reason} (error code: {code})");
        if !text.is_empty() {
            said.push_str(": ");
            said.push_str(&text);
        }
        Self { status, said }
    }
}

/// The text of an error object: its `message`, and a line for each error
/// its `errors` hold (`In {path}: {messages}`).
fn text_of(members: &Map<String, Value>) -> String {
    let base = members.get("message").map(python_str).unwrap_or_default();
    let Some(Value::Object(errors)) = members.get("errors").filter(|errors| truthy(errors)) else {
        return base;
    };
    let mut flat = Vec::new();
    flattened(errors, "", &mut flat);
    let lines: Vec<String> = flat
        .into_iter()
        .map(|(path, said)| format!("In {path}: {said}"))
        .collect();
    format!("{base}\n{}", lines.join("\n"))
}

/// discord.py's `_flatten_error_dict`: each error under its dotted path,
/// the messages of an `_errors` list joined by a space.
fn flattened(errors: &Map<String, Value>, under: &str, flat: &mut Vec<(String, String)>) {
    for (name, value) in errors {
        let path = if under.is_empty() {
            name.clone()
        } else {
            format!("{under}.{name}")
        };
        let Value::Object(members) = value else {
            flat.push((path, python_str(value)));
            continue;
        };
        match members.get("_errors") {
            Some(Value::Array(listed)) => {
                let said: Vec<String> = listed
                    .iter()
                    .map(|error| error.get("message").map(python_str).unwrap_or_default())
                    .collect();
                flat.push((path, said.join(" ")));
            }
            _ => flattened(members, &path, flat),
        }
    }
}

/// Python's truth of a JSON value.
pub(super) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
}
