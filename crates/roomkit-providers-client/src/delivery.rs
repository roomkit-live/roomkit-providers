//! What the providers that deliver a room's messages to a vendor do alike
//! (RFC Appendix A, a transport channel's provider): the result of a
//! failed delivery, in the words of Python's `roomkit.providers.http_errors`,
//! the bodies an email takes of an event's content, the text and the
//! pictures an SMS or an RCS message takes of it ([`sms_body`],
//! [`media_urls`]), and an RCS send's result ([`rcs_result`]).
//!
//! Such a provider answers a refusal with a result, never an error: it
//! reads every answer itself ([`Client::answer`](crate::Client::answer)),
//! as Python's read what `raise_for_status` raises.

use std::fmt::Write as _;
use std::time::Instant;

use roomkit::telemetry::{RecordMetricOptions, current_telemetry};
use roomkit_core::model::{EventContent, Metadata, ProviderResult, python_float};
use roomkit_core::rules::python_repr;
use serde_json::Value;

use crate::failure::retryable_status;
use crate::{Answered, Exit, Failure};

mod rcs;
mod sms;

pub use self::rcs::rcs_result;
pub use self::sms::{media_urls, sms_body};

/// What a vendor's provider reads of the JSON body of a refusal of status
/// 400: the result's error and its data, Python's `parse_400` callback.
/// `None` where the body states nothing it reads, for `invalid_request`.
pub type ReadRefusal = fn(&Value) -> Option<(String, Metadata)>;

/// The result of an answer whose status is no success, as Python's
/// `handle_http_error` words an `HTTPStatusError`: `auth_error` for 401,
/// `rate_limit` for 429, what `read_400` reads of a 400's JSON body, else
/// `invalid_request`, and `http_<status>` for any other status, a redirect
/// included; declared retryable by its status ([`refused_with_status`]).
///
/// What `read_400` reads is the server's: it is handed on without a
/// secret `exit` knows, which Python's result would repeat.
#[must_use]
pub fn refused(exit: &Exit, answered: &Answered, read_400: Option<ReadRefusal>) -> ProviderResult {
    let status = answered.status;
    let result = match status {
        401 => failed("auth_error"),
        429 => failed("rate_limit"),
        400 => {
            let body = json_of(&answered.body);
            let read = read_400.zip(body).and_then(|(read, body)| read(&body));
            match read {
                Some((error, metadata)) => refused_as_said(exit, &error, metadata),
                None => failed("invalid_request"),
            }
        }
        status => failed(format!("http_{status}")),
    };
    refused_with_status(status, result)
}

/// `result`, a vendor's refusal of a request it answered with HTTP
/// `status`, declared as Python's `refused_with_status` declares it: its
/// `metadata["retryable"]`, which the delivery's retry policy believes
/// (RFC §5.13), true for a status [`retryable_status`] names (Python's
/// `RETRYABLE_STATUS_CODES`), false for any other.
#[must_use]
pub fn refused_with_status(status: u16, mut result: ProviderResult) -> ProviderResult {
    let retryable = Value::Bool(retryable_status(status));
    result.metadata.insert("retryable".to_owned(), retryable);
    result
}

/// A refusal a retry would meet again, as Python's `final_refusal`: an
/// event that holds nothing the vendor takes (`empty_message`), a media it
/// cannot send, or a recipient that is no destination; `error`, declared
/// not retryable.
#[must_use]
pub fn final_refusal(error: impl Into<String>) -> ProviderResult {
    let mut refusal = failed(error);
    refusal
        .metadata
        .insert("retryable".to_owned(), Value::Bool(false));
    refusal
}

/// `failure`, of a send that goes out as several messages, once the
/// messages before it went out with the results `sent`, as Python's
/// `partly_sent`: a retry sends the whole event again, so once one went
/// out the failure is declared not retryable, and carries what went out as
/// [`fully_sent`] names it: the first message's id as
/// `provider_message_id` and every id in `metadata["sent_message_ids"]`.
/// With nothing sent, `failure` as it is.
#[must_use]
pub fn partly_sent(mut failure: ProviderResult, sent: &[ProviderResult]) -> ProviderResult {
    if sent.is_empty() {
        return failure;
    }
    let ids = ids_of(sent);
    failure.provider_message_id = ids.first().cloned();
    let metadata = &mut failure.metadata;
    metadata.insert("retryable".to_owned(), Value::Bool(false));
    metadata.insert("sent_message_ids".to_owned(), Value::from(ids));
    failure
}

/// The result of a send that went out whole as the messages `sent`, in
/// order, as Python's `fully_sent`: its first message's id as
/// `provider_message_id`, and every id in `metadata["sent_message_ids"]`,
/// as [`partly_sent`] names the messages a failure leaves sent. A provider
/// that can send an event as several messages answers every success so,
/// one message or many.
#[must_use]
pub fn fully_sent(sent: &[ProviderResult]) -> ProviderResult {
    let ids = ids_of(sent);
    let mut result = ProviderResult::new(true);
    result.provider_message_id = ids.first().cloned();
    result
        .metadata
        .insert("sent_message_ids".to_owned(), Value::from(ids));
    result
}

/// The ids of the messages of `sent` that have one, in order.
fn ids_of(sent: &[ProviderResult]) -> Vec<String> {
    sent.iter()
        .filter_map(|result| result.provider_message_id.clone())
        .filter(|id| !id.is_empty())
        .collect()
}

/// `value` as Python's `str()` writes what JSON reads it as, which a
/// vendor's reader of a refusal puts in its words (`f"twilio_{code}"`): a
/// string as it is, `None`, `True` and `False`, an integer in its digits,
/// a float in Python's form, a list and a dict as Python's `repr` writes
/// them, their strings quoted.
#[must_use]
pub fn python_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            repr_of(value)
        }
    }
}

/// `value` as Python's `repr()` writes what JSON reads it as.
fn repr_of(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => match (number.as_i64(), number.as_u64(), number.as_f64()) {
            (Some(integer), ..) => integer.to_string(),
            (None, Some(integer), _) => integer.to_string(),
            (None, None, Some(float)) => python_float(float),
            (None, None, None) => number.to_string(),
        },
        Value::String(text) => python_repr(text),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(repr_of).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(members) => {
            let members: Vec<String> = members
                .iter()
                .map(|(name, member)| format!("{}: {}", python_repr(name), repr_of(member)))
                .collect();
            format!("{{{}}}", members.join(", "))
        }
    }
}

/// The JSON document `body` holds, as Python's `json.loads` of its bytes
/// reads it: past the byte order mark it may start with.
#[must_use]
pub fn json_of(body: &[u8]) -> Option<Value> {
    serde_json::from_slice(crate::failure::past_mark(body)).ok()
}

/// The failed result of a refusal its vendor's reader states: `error` and
/// `metadata`, what the server said, handed on without a secret `exit`
/// knows, which Python's result would repeat. For a provider that reads
/// its vendor's refusals its own way, not as [`refused`] does.
#[must_use]
pub fn refused_as_said(exit: &Exit, error: &str, mut metadata: Metadata) -> ProviderResult {
    metadata
        .values_mut()
        .for_each(|value| without_secrets(exit, value));
    ProviderResult {
        error: Some(exit.out_of(error)),
        metadata,
        ..ProviderResult::new(false)
    }
}

/// `value` with every text it holds out of `exit`'s secrets.
fn without_secrets(exit: &Exit, value: &mut Value) {
    match value {
        Value::String(text) => *text = exit.out_of(text),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| without_secrets(exit, item)),
        Value::Object(members) => {
            members
                .values_mut()
                .for_each(|member| without_secrets(exit, member));
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// The result of a delivery whose request got no answer, as Python's
/// `handle_http_error` words what httpx raises: `timeout` for a request that
/// outlasted its timeout, else the failure's words, as `failure` leaves
/// through `exit`.
#[must_use]
pub fn unanswered(exit: &Exit, failure: &Failure) -> ProviderResult {
    if failure
        .transport_of()
        .is_some_and(|transport| transport.timed_out)
    {
        return failed("timeout");
    }
    failed(exit.leave(failure).message)
}

/// Records how long a send's request took since `started`,
/// `roomkit.delivery.send_ms`, on the telemetry of the kit whose call this
/// is, as Python's delivery providers write it on the telemetry their
/// channel hands them: in milliseconds, under `provider`, the name of the
/// provider's Python class. Nothing outside a kit's call.
pub fn record_send_ms(provider: &str, started: Instant) {
    let Some(telemetry) = current_telemetry() else {
        return;
    };
    let milliseconds = started.elapsed().as_secs_f64() * 1000.0;
    let options = RecordMetricOptions {
        unit: "ms".to_owned(),
        attributes: Metadata::from_iter([("provider".to_owned(), Value::from(provider))]),
    };
    telemetry.record_metric("roomkit.delivery.send_ms", milliseconds, options);
}

/// A result that says the delivery failed, and why.
#[must_use]
pub fn failed(error: impl Into<String>) -> ProviderResult {
    ProviderResult {
        error: Some(error.into()),
        ..ProviderResult::new(false)
    }
}

/// A form's body as httpx writes the `data` of a request: each name and
/// value encoded as Python's `urllib.parse.quote_plus`, a letter, a digit
/// and `_.-~` as they are, a space as `+`, any other byte of its UTF-8 as
/// `%XX`; the pairs in order, joined by `&`.
#[must_use]
pub fn python_form<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let encoded: Vec<String> = pairs
        .into_iter()
        .map(|(name, value)| format!("{}={}", quote_plus(name), quote_plus(value)))
        .collect();
    encoded.join("&")
}

/// `text` as Python's `quote_plus` writes it.
fn quote_plus(text: &str) -> String {
    let mut written = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                written.push(char::from(byte));
            }
            b' ' => written.push('+'),
            other => {
                // Writing to a `String` does not fail.
                let _infallible = write!(written, "%{other:02X}");
            }
        }
    }
    written
}

/// The plain text and the HTML an email carries of `content`, Python's
/// `_extract_body`: a rich text's body as HTML, whatever its format; a
/// text's, a system message's or a template's body as plain text, a
/// template without one written `None`, as Python's `str(None)`; nothing
/// for any other content, which leaves the email empty.
#[must_use]
pub fn email_body(content: &EventContent) -> (String, String) {
    match content {
        EventContent::Rich(rich) => (String::new(), rich.body.clone()),
        EventContent::Text(text) => (text.body.clone(), String::new()),
        EventContent::System(system) => (system.body.clone(), String::new()),
        EventContent::Template(template) => {
            let body = template.body.as_deref().unwrap_or("None");
            (body.to_owned(), String::new())
        }
        EventContent::Media(_)
        | EventContent::Location(_)
        | EventContent::Audio(_)
        | EventContent::Video(_)
        | EventContent::Composite(_)
        | EventContent::Edit(_)
        | EventContent::Delete(_)
        | EventContent::ToolCall(_)
        | _ => (String::new(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderMap;
    use serde_json::json;

    use super::*;

    fn answered(status: u16, body: &str) -> Answered {
        Answered {
            status,
            headers: HeaderMap::new(),
            body: body.as_bytes().to_vec(),
        }
    }

    fn first_message(body: &Value) -> Option<(String, Metadata)> {
        let message = body.get("message")?.as_str()?;
        Some((message.to_owned(), Metadata::new()))
    }

    /// Python's `refused_with_status`: a refusal of a transient status may
    /// pass on a retry, any other is final, whatever its words.
    #[test]
    fn a_refusal_declares_whether_a_retry_may_mend_it() {
        let exit = crate::harness::exit("test", []);
        let retryable = |status, body| {
            let result = refused(&exit, &answered(status, body), Some(first_message));
            result.metadata.get("retryable").cloned()
        };
        for status in [408, 409, 429, 500, 503, 529, 599] {
            assert_eq!(retryable(status, ""), Some(json!(true)), "{status}");
        }
        for status in [302, 400, 401, 403, 404, 413, 422, 425, 600] {
            assert_eq!(retryable(status, ""), Some(json!(false)), "{status}");
        }
        let read = refused(
            &exit,
            &answered(400, r#"{"message": "bad"}"#),
            Some(first_message),
        );
        assert_eq!(
            read.metadata,
            Metadata::from_iter([("retryable".to_owned(), json!(false))])
        );
    }

    /// Python's `final_refusal`: a refusal no retry mends, declared so.
    #[test]
    fn a_final_refusal_is_declared_not_retryable() {
        let refusal = final_refusal("empty_message");
        assert_eq!(refusal.error.as_deref(), Some("empty_message"));
        assert!(!refusal.success);
        assert_eq!(
            refusal.metadata,
            Metadata::from_iter([("retryable".to_owned(), json!(false))])
        );
    }

    /// Python's `partly_sent`: once a part went out, the failure is final,
    /// with the first id and every id sent; with none, as it is.
    #[test]
    fn a_failure_after_a_part_went_out_is_final_and_keeps_the_ids() {
        let sent = |id: Option<&str>| ProviderResult {
            provider_message_id: id.map(str::to_owned),
            ..ProviderResult::new(true)
        };
        let failure = || ProviderResult {
            metadata: Metadata::from_iter([
                ("description".to_owned(), json!("busy")),
                ("retryable".to_owned(), json!(true)),
            ]),
            ..failed("telegram_503")
        };
        assert_eq!(partly_sent(failure(), &[]), failure());
        let after = partly_sent(failure(), &[sent(Some("1")), sent(None), sent(Some("3"))]);
        assert_eq!(after.provider_message_id.as_deref(), Some("1"));
        assert_eq!(
            serde_json::to_value(&after.metadata).unwrap().to_string(),
            r#"{"description":"busy","retryable":false,"sent_message_ids":["1","3"]}"#
        );
        let no_id = partly_sent(failure(), &[sent(Some(""))]);
        assert_eq!(no_id.provider_message_id, None);
        assert_eq!(no_id.metadata["sent_message_ids"], json!([]));
    }

    /// Python's `fully_sent`: a send that went out whole names its first
    /// message, and lists every id, one message or many.
    #[test]
    fn a_send_that_went_out_whole_names_its_first_message_and_every_id() {
        let sent = |id: Option<&str>| ProviderResult {
            provider_message_id: id.map(str::to_owned),
            ..ProviderResult::new(true)
        };
        let whole = fully_sent(&[sent(Some("1")), sent(None), sent(Some("3"))]);
        assert!(whole.success);
        assert_eq!(whole.provider_message_id.as_deref(), Some("1"));
        assert_eq!(
            serde_json::to_value(&whole.metadata).unwrap().to_string(),
            r#"{"sent_message_ids":["1","3"]}"#
        );
        let alone = fully_sent(&[sent(Some("7"))]);
        assert_eq!(alone.provider_message_id.as_deref(), Some("7"));
        assert_eq!(alone.metadata["sent_message_ids"], json!(["7"]));
        let no_id = fully_sent(&[sent(None)]);
        assert_eq!(no_id.provider_message_id, None);
        assert_eq!(no_id.metadata["sent_message_ids"], json!([]));
    }

    /// Python's categories, each status to its words.
    #[test]
    fn a_refusal_is_worded_by_its_status() {
        let exit = crate::harness::exit("test", []);
        let error =
            |status, body| refused(&exit, &answered(status, body), Some(first_message)).error;
        assert_eq!(error(401, "{}").as_deref(), Some("auth_error"));
        assert_eq!(error(429, "").as_deref(), Some("rate_limit"));
        assert_eq!(error(400, r#"{"message": "bad"}"#).as_deref(), Some("bad"));
        assert_eq!(
            error(400, r#"{"other": 1}"#).as_deref(),
            Some("invalid_request")
        );
        assert_eq!(error(400, "not json").as_deref(), Some("invalid_request"));
        assert_eq!(error(302, "").as_deref(), Some("http_302"));
        assert_eq!(error(503, "").as_deref(), Some("http_503"));
        let unread = refused(&exit, &answered(400, r#"{"message": "bad"}"#), None);
        assert_eq!(unread.error.as_deref(), Some("invalid_request"));
    }

    /// A body Python's `json.loads` reads past its byte order mark.
    #[test]
    fn a_refusal_that_starts_with_a_byte_order_mark_is_read() {
        let exit = crate::harness::exit("test", []);
        let marked = answered(400, "\u{feff}{\"message\": \"bad\"}");
        let read = refused(&exit, &marked, Some(first_message));
        assert_eq!(read.error.as_deref(), Some("bad"));
    }

    /// The key a server repeats is not handed on, where Python's result
    /// repeats it: as it is, among characters that show nothing, or in the
    /// data the result carries.
    #[test]
    fn a_refusal_hands_on_no_key() {
        let exit = crate::harness::exit("test", ["the-configured-key".to_owned()]);
        let said = |body: &str| refused(&exit, &answered(400, body), Some(first_message));
        let plain = said(r#"{"message": "bad key the-configured-key"}"#);
        assert_eq!(plain.error.as_deref(), Some("bad key [***]"));
        let hidden = said("{\"message\": \"bad key the-config\u{200b}ured-key\"}");
        assert_eq!(hidden.error.as_deref(), Some("bad key [***]"));
        let unchanged = said(r#"{"message": "two\nlines"}"#);
        assert_eq!(unchanged.error.as_deref(), Some("two\nlines"));
        let with_data = |body: &Value| {
            let detail = body.get("detail")?.clone();
            Some((
                "refused".to_owned(),
                Metadata::from_iter([("detail".to_owned(), detail)]),
            ))
        };
        let echoed = answered(400, r#"{"detail": ["key the-configured-key"]}"#);
        let read = refused(&exit, &echoed, Some(with_data));
        assert_eq!(read.metadata["detail"], serde_json::json!(["key [***]"]));
    }

    /// What Python's `f"{code}"` writes of each value JSON reads.
    #[test]
    fn a_value_is_written_as_python_s_str_writes_it() {
        let said = |value: Value| python_str(&value);
        assert_eq!(said(json!("21610")), "21610");
        assert_eq!(said(json!(21211)), "21211");
        assert_eq!(said(json!(null)), "None");
        assert_eq!(said(json!(true)), "True");
        assert_eq!(said(json!(1.0)), "1.0");
        assert_eq!(said(json!(1e16)), "1e+16");
        assert_eq!(said(json!([1, "a", null])), "[1, 'a', None]");
        assert_eq!(said(json!({"k": false})), "{'k': False}");
    }

    /// The bytes Python's `urlencode` writes, `*` and `~` among them.
    #[test]
    fn a_form_is_written_as_python_writes_it() {
        let form = python_form([("to", "a+b@x.example"), ("body", "1 * 2 ~ é&=")]);
        assert_eq!(form, "to=a%2Bb%40x.example&body=1+%2A+2+~+%C3%A9%26%3D");
    }

    /// The bodies Python's `_extract_body` reads, and the contents it
    /// leaves empty.
    #[test]
    fn an_email_takes_a_text_as_plain_and_a_rich_text_as_html() {
        let content = |value| serde_json::from_value::<EventContent>(value).unwrap();
        let body = |value| email_body(&content(value));
        let text = body(json!({"type": "text", "body": "hi"}));
        assert_eq!(text, ("hi".to_owned(), String::new()));
        let rich = body(json!({"type": "rich", "body": "**hi**"}));
        assert_eq!(rich, (String::new(), "**hi**".to_owned()));
        let template = body(json!({"type": "template", "template_id": "code"}));
        assert_eq!(template, ("None".to_owned(), String::new()));
        let media = body(
            json!({"type": "media", "url": "https://a.example/a.png", "mime_type": "image/png"}),
        );
        assert_eq!(media, (String::new(), String::new()));
    }
}
