//! What the image providers of OpenRouter, xAI and Meta read alike, as
//! RoomKit's Python providers do: how a request lost in transport is tried
//! again, a refusal in the words of the `openai` SDK's status error, and a
//! count as Python's `int()` makes it.

use roomkit_ai::ProviderError;
use roomkit_ai::image::PAID_GENERATION_RETRYABLE;
use roomkit_providers_client::failure::{MESSAGE_LIMIT, own, told};
use roomkit_providers_client::{Exit, Failure};
use serde_json::Value;

/// The client's `failure` as the provider's: a request lost in transport is
/// tried again only where it never left, the vendor having run nothing
/// (Python's `never_sent`).
pub(super) fn failed(exit: &Exit, failure: &Failure) -> ProviderError {
    let mut error = exit.leave(failure);
    if let Some(transport) = failure.transport_of() {
        error.retryable = transport.unsent;
    }
    error
}

/// The failure of a request the vendor refused, as Python's
/// `status_error_text` words it: its status and what it answered, the body
/// after `Error code: <status> - ` when it is JSON, else the text alone.
/// Tried again only where the vendor ran nothing
/// (`PAID_GENERATION_RETRYABLE`).
pub(super) fn sdk_refusal(status: u16, body: &[u8]) -> Failure {
    let answered = String::from_utf8_lossy(body);
    let text = answered.trim();
    let said = if text.is_empty() {
        vec![own(format!("Error code: {status}"))]
    } else if serde_json::from_str::<Value>(text).is_ok() {
        vec![
            own(format!("Error code: {status} - ")),
            told(text.to_owned(), MESSAGE_LIMIT),
        ]
    } else {
        vec![told(text.to_owned(), MESSAGE_LIMIT)]
    };
    let retryable = PAID_GENERATION_RETRYABLE.contains(&status);
    Failure::said(said, retryable, Some(status))
}

/// A count an answer writes, whole as Python's `int()` makes it: a fraction
/// truncated. `None` for a value that is no number.
pub(super) fn count_of(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_f64().map(f64_whole))
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "Python's int() of a float truncates; a count past 64 bits saturates"
)]
fn f64_whole(value: f64) -> i64 {
    value.trunc() as i64
}
