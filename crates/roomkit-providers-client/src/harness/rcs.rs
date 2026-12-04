//! The replay of an RCS provider's cases (RFC Appendix A.7): what a case
//! asks of `send` or of `check_capability`, replayed as every delivery
//! provider's is (the harness's own `delivery` module). Its signature
//! checks and its webhook parsers are replayed as an SMS provider's are
//! ([`sms::webhook`](super::sms::webhook)).
//!
//! A send case's request is what a channel hands `send`: the content of the
//! event the room delivers, the recipient, and the fallback setting, read
//! as Python's providers read it (`if fallback:`); what Python gave is the
//! `RCSDeliveryResult` it returned, `channel_used` and `fallback` among it.
//! A capability case's request is the number `check_capability` is asked
//! about; what Python gave is the boolean it answered.

use std::future::Future;
use std::pin::Pin;

use roomkit::providers::rcs::RcsDeliveryResult;
use roomkit_ai::ProviderError;
use roomkit_core::model::{EventContent, RoomEvent};
use serde::Deserialize;
use serde_json::Value;

use super::delivery::{self, Given, Kind, event_of, written};
pub use super::delivery::{MEASURES, REFUSED, RESULT, UNBUILT};
use super::fake::Door;
use super::named::Named;
use super::self_test::Wrong;
use super::{Case, Fixture, Replayed, Replays};

/// The call of a send, `send(event, to, *, fallback)`.
pub const RCS_SEND: &str = "rcs_send";

/// The call of a check of a number, `check_capability(phone_number)`.
pub const RCS_CAPABILITY: &str = "rcs_check_capability";

/// A future of what an RCS send gave.
pub type Sent<'a> =
    Pin<Box<dyn Future<Output = Result<RcsDeliveryResult, ProviderError>> + Send + 'a>>;

/// A future of what a check of a number gave.
pub type Checked<'a> = Pin<Box<dyn Future<Output = Result<bool, ProviderError>> + Send + 'a>>;

/// What an RCS provider's call is handed: a send's arguments, or the
/// number a check is asked about.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum Asked {
    /// What a channel hands `send`.
    Send(Box<AskedSend>),
    /// What `check_capability` is asked about.
    Capability(AskedCapability),
}

/// What a channel hands an RCS provider's `send`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AskedSend {
    content: EventContent,
    to: String,
    fallback: Value,
}

/// The number a check of capability is asked about.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AskedCapability {
    phone_number: String,
}

/// An RCS provider the replay asks to send and to check a number: its
/// `send(event, to, *, fallback)` and `check_capability(phone_number)`, an
/// error standing for what Python's raises.
pub trait Delivers {
    /// The member of the provider's configuration that holds its key, which
    /// its fixture names `<config key>` where a request carries it:
    /// `auth_token`, `api_key`.
    const KEY: &'static str;

    /// Sends `event` to `to`, allowed to fall back to SMS when `fallback`.
    fn delivered<'a>(&'a self, event: &'a RoomEvent, to: &'a str, fallback: bool) -> Sent<'a>;

    /// Whether `phone_number` takes RCS.
    fn checked<'a>(&'a self, phone_number: &'a str) -> Checked<'a>;
}

/// The calls of an RCS provider, as the replay asks them.
struct RcsCall;

impl<P: Delivers + Sync> Kind<P> for RcsCall {
    type Asked = Asked;

    const CALLS: &'static [&'static str] = &[RCS_SEND, RCS_CAPABILITY];

    fn key(case: &Case) -> String {
        let key = case.config.get(P::KEY).and_then(Value::as_str);
        key.unwrap_or_default().to_owned()
    }

    fn sent<'a>(provider: &'a P, asked: &'a Asked) -> Given<'a> {
        match asked {
            Asked::Send(asked) => written(async move {
                let event = event_of(asked.content.clone());
                let fallback = python_truth(&asked.fallback);
                provider.delivered(&event, &asked.to, fallback).await
            }),
            Asked::Capability(asked) => written(provider.checked(&asked.phone_number)),
        }
    }
}

/// Whether Python's `if value:` holds: not for `null`, `false`, zero, an
/// empty text, list or object.
fn python_truth(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(truth) => *truth,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
}

/// Replays `case`, a case of `fixture` that calls an RCS provider: as
/// [`replay`](super::replay) for a model's.
pub async fn replay<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    case: &Case,
    door: &Door,
) -> Replayed {
    delivery::replay::<P, RcsCall>(fixture, case, door).await
}

/// Replays every case of `fixture`, an RCS provider's: how many replayed as
/// Python, and how many are among `named` and differ and do as their entry
/// states. Fails for a case that is neither, and for a named case that
/// replays as Python.
pub async fn replayed_or_named<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    named: &Named,
) -> (usize, usize) {
    delivery::replayed_or_named::<P, RcsCall>(fixture, named).await
}

/// Replays the case `name` of `fixture`, requires that it is as Python,
/// then requires the replay to refuse each of `wrongs`, with its word in
/// what is said: the self-test of what an RCS replay compares.
pub async fn refuses<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    name: &str,
    wrongs: &[Wrong],
) {
    delivery::refuses::<P, RcsCall>(fixture, name, wrongs).await;
}

/// Results of an RCS send that are not Python's: another channel, a
/// fallback that is not the one Python said.
pub const CHANNEL: [Wrong; 2] = [
    ("another channel", "the result", |r| {
        delivery::result_mut(r)["channel_used"] = Value::from("another");
    }),
    ("another fallback", "the result", |r| {
        let result = delivery::result_mut(r);
        result["fallback"] = Value::from(result["fallback"] != Value::Bool(true));
    }),
];

/// An answer of a check of a number that is not Python's.
pub const CAPABLE: [Wrong; 1] = [("the other answer", "the result", |r| {
    let answer = delivery::result_mut(r);
    *answer = Value::from(*answer != Value::Bool(true));
})];

/// A check of a number asked otherwise than Python asked it: another path,
/// a body's method. Its request has no body, which the send's wrongs
/// change.
pub const ASKED: [Wrong; 2] = [
    ("another path", "request 0: GET /another", |r| {
        r.seen[0].target = String::from("/another");
    }),
    ("another method", "request 0: POST", |r| {
        r.seen[0].method = String::from("POST");
    }),
];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::python_truth;

    #[test]
    fn a_fallback_is_read_as_python_s_if_reads_it() {
        let read: Vec<bool> = [
            json!(true),
            json!(false),
            json!(null),
            json!(0),
            json!(0.0),
            json!(2),
            json!(""),
            json!("no"),
            json!([]),
            json!([0]),
            json!({}),
        ]
        .iter()
        .map(python_truth)
        .collect();
        let python = [
            true, false, false, false, false, true, false, true, false, true, false,
        ];
        assert_eq!(read, python);
    }
}
