//! The replay of a Buzz provider's cases: a room's send, a reaction added
//! and one retracted, posted to a relay's HTTP bridge, replayed as every
//! delivery provider's are (the harness's own `delivery` module); and the
//! relay source's sessions with a relay, served by a local fake of one
//! ([`relay`]) and compared as [`session`] writes them.
//!
//! A case's request names its method (`method`) and holds its arguments:
//! for a send, the content of the event the room delivers, the channel and
//! the event's `thread_id`; for a reaction, the target and the emoji; for a
//! retraction, the reaction. What Python gave is the `ProviderResult` the
//! method returned.
//!
//! Every event the client signs carries its id, its signature and its
//! creation time, which no replay draws again: the fixture writes `<id>`,
//! `<sig>` and `<now>` in their place, and so does a replay, once it
//! checked them ([`Verifies`]): the id and the signature verify, the time
//! lies within the replay. NIP-98's authorization is checked as well: its
//! `<nonce>` a UUID, its `<body sha256>` the hash of the body it goes with.
//!
//! The fixture is read as Python wrote it, translated where the client
//! differs from httpx in how it is written ([`read`]):
//!
//! - httpx names itself in a request's `User-Agent`. The provider names its
//!   client, as every provider of the workspace does
//!   ([`USER_AGENT`](crate::USER_AGENT)): the recorded agent is left out.
//! - The fixture writes the authorization decoded, an object; a replay
//!   decodes the header it sees, and both are compared as one text,
//!   `Nostr <event>`.
//! - `<port>`, the fake's port, is a port of its own in the request's URL,
//!   which only its path is compared of, and in the relay URL the provider
//!   is configured with, which it is pointed away from; in the
//!   authorization, the fake's port a replay sees is written `<port>`.
//! - The fake answered Python's refusals with a body `json.dumps` wrote:
//!   the replay's fake answers the same bytes, which the provider's words
//!   repeat.
//! - `<posted id>`, in the bridge's answer, is answered as it is written: a
//!   result that names it names what the bridge answered.
//! - Python's provider writes no measure (it runs under no telemetry), and
//!   its fixture records none: a case expects none written.

pub mod reach;
pub mod relay;
mod served;
pub mod session;
mod signed;

use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

use roomkit_core::model::{EventContent, RoomEvent};
use serde::Deserialize;
use serde_json::Value;

use super::delivery::{self, Given, Kind, written};
pub use super::delivery::{RESULT, Sent};
use super::fake::Door;
use super::named::Named;
use super::self_test::Wrong;
use super::{Case, Fixture, Replayed, Replays};

/// The call of every case: `send`, `send_reaction` or `remove_reaction`,
/// as the request's `method` names it.
pub const BUZZ_CALL: &str = "buzz_call";

/// What a fixture writes in place of what no replay draws again.
const ID: &str = "<id>";
const SIG: &str = "<sig>";
const NOW: &str = "<now>";
const NONCE: &str = "<nonce>";
const BODY_SHA256: &str = "<body sha256>";
const PORT: &str = "<port>";

/// The port the fixture's `<port>` is read as where a URL must parse: a
/// port nothing is sent to, since the provider is pointed at the fake.
const NO_PORT: &str = "9";

/// The kind of NIP-98's event.
const KIND_HTTP_AUTH: u64 = 27235;

/// The checks a replay cannot make by itself: a Nostr event's id and
/// signature, and a body's hash. The provider's crate makes them, with the
/// library it builds its events with.
pub trait Verifies {
    /// Whether `event`, as NIP-01 writes it, is an event whose id is the
    /// hash of its fields and whose signature its author made.
    fn verifies(event: &Value) -> bool;

    /// The SHA-256 of `bytes`, in lowercase hex.
    fn sha256(bytes: &[u8]) -> String;
}

/// The fixture `text` writes, translated where the client differs from
/// httpx in how it is written (the module's documentation).
#[must_use]
pub fn read(text: &str) -> Fixture {
    let mut fixture: Value = serde_json::from_str(text).unwrap();
    for case in fixture["cases"].as_array_mut().unwrap() {
        if let Some(relay) = case["config"]["relay_url"].as_str() {
            case["config"]["relay_url"] = Value::from(relay.replace(PORT, NO_PORT));
        }
        for exchange in case["exchanges"].as_array_mut().unwrap() {
            translated(exchange);
        }
        case["expected"]["measures"] = Value::Array(Vec::new());
    }
    serde_json::from_value(fixture).unwrap()
}

/// An exchange of the fixture as the replay serves and compares it.
fn translated(exchange: &mut Value) {
    let request = &mut exchange["request"];
    let url = request["url"].as_str().unwrap().replace(PORT, NO_PORT);
    request["url"] = Value::from(url);
    let headers = request["headers"].as_object_mut().unwrap();
    headers.remove("user-agent");
    if let Some(authorization) = headers.get_mut("authorization")
        && authorization.is_object()
    {
        let scheme = authorization["scheme"].as_str().unwrap();
        *authorization = Value::from(format!("{scheme} {}", authorization["event"]));
    }
    let response = &mut exchange["response"];
    let refused = response["status"]
        .as_u64()
        .is_some_and(|status| status >= 400);
    if refused && let Some(json) = response.as_object_mut().unwrap().remove("json") {
        response["text"] = Value::from(python_json(&json));
    }
}

/// What a case asks of a Buzz provider: the method and its arguments, as
/// Python's are named.
#[derive(Debug, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum Asked {
    /// `send(event, to)`, the event an agent's message of `content` whose
    /// `channel_data.thread_id` is `thread_id`.
    Send {
        /// The content of the event the room delivers.
        content: Box<EventContent>,
        /// The Buzz channel, a UUID.
        to: String,
        /// The event the message answers.
        thread_id: Option<String>,
    },
    /// `send_reaction(target_event_id, emoji)`.
    SendReaction {
        /// The event reacted to.
        target_event_id: String,
        /// The emoji.
        emoji: String,
    },
    /// `remove_reaction(reaction_event_id)`.
    RemoveReaction {
        /// The reaction retracted.
        reaction_event_id: String,
    },
}

/// A Buzz provider the replay asks: each method of [`Asked`], an error
/// standing for what Python's raised.
pub trait Buzzes: Verifies {
    /// Sends `event` to the Buzz channel `to`.
    fn sent<'a>(&'a self, event: &'a RoomEvent, to: &'a str) -> Sent<'a>;

    /// Adds the reaction `emoji` to `target_event_id`.
    fn reacted<'a>(&'a self, target_event_id: &'a str, emoji: &'a str) -> Sent<'a>;

    /// Retracts the reaction `reaction_event_id`.
    fn unreacted<'a>(&'a self, reaction_event_id: &'a str) -> Sent<'a>;
}

/// A Buzz provider's calls, as the replay asks them.
struct BuzzCall;

impl<P: Buzzes + Sync> Kind<P> for BuzzCall {
    type Asked = Asked;

    const CALLS: &'static [&'static str] = &[BUZZ_CALL];

    fn key(case: &Case) -> String {
        let key = case.config.get("private_key").and_then(Value::as_str);
        key.unwrap_or_default().to_owned()
    }

    fn sent<'a>(provider: &'a P, asked: &'a Asked) -> Given<'a> {
        written(async move {
            match asked {
                Asked::Send {
                    content,
                    to,
                    thread_id,
                } => {
                    let mut event = delivery::event_of((**content).clone());
                    if let Some(thread_id) = thread_id {
                        let thread_id = Value::from(thread_id.as_str());
                        event.channel_data.insert("thread_id".to_owned(), thread_id);
                    }
                    provider.sent(&event, to).await
                }
                Asked::SendReaction {
                    target_event_id,
                    emoji,
                } => provider.reacted(target_event_id, emoji).await,
                Asked::RemoveReaction { reaction_event_id } => {
                    provider.unreacted(reaction_event_id).await
                }
            }
        })
    }
}

/// Replays `case`, a case of `fixture` that calls a Buzz provider: as
/// [`replay`](super::replay) for a model's, each request seen written as
/// the fixture writes Python's once its signed events are checked.
pub async fn replay<P: Replays + Buzzes + Sync>(
    fixture: &Fixture,
    case: &Case,
    door: &Door,
) -> Replayed {
    let since = now();
    let mut replayed = delivery::replay::<P, BuzzCall>(fixture, case, door).await;
    let within = since..=now();
    for seen in &mut replayed.seen {
        signed::written_as_python::<P>(seen, &within);
    }
    replayed
}

/// Replays every case of `fixture`, a Buzz provider's: how many replayed as
/// Python, and how many are among `named` and differ and do as their entry
/// states.
pub async fn replayed_or_named<P: Replays + Buzzes + Sync>(
    fixture: &Fixture,
    named: &Named,
) -> (usize, usize) {
    let named_cases = named.stated();
    let (mut as_python, mut otherwise, mut failures) = (0, 0, Vec::new());
    let door = Door::open().await;
    for case in &fixture.cases {
        let replayed = replay::<P>(fixture, case, &door).await;
        match super::judged::<P>(case, named_cases.get(case.name.as_str()), &replayed) {
            Ok(true) => as_python += 1,
            Ok(false) => otherwise += 1,
            Err(wrong) => failures.push(format!("{}: {wrong}", case.name)),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    (as_python, otherwise)
}

/// Replays the case `name` of `fixture`, requires that it is as Python,
/// then requires the replay to refuse each of `wrongs`, with its word in
/// what is said: the self-test of what a Buzz replay compares.
pub async fn refuses<P: Replays + Buzzes + Sync>(fixture: &Fixture, name: &str, wrongs: &[Wrong]) {
    let case = fixture.case(name);
    let door = Door::open().await;
    for (what, word, wrong) in wrongs {
        let mut replayed = replay::<P>(fixture, case, &door).await;
        assert_eq!(
            super::compare::differences(case, &replayed),
            Vec::<String>::new(),
            "{name}"
        );
        wrong(&mut replayed);
        let found = super::compare::differences(case, &replayed);
        let said = found.iter().any(|difference| difference.contains(word));
        assert!(said, "{name}, {what}: {found:?}");
    }
}

/// Signed events that are not as Python's: an event whose signature does
/// not verify, an authorization of another body.
pub const SIGNED: [Wrong; 2] = [
    ("a body signed by no one", "its body", |r| {
        let seen = &mut r.seen[0];
        let mut body: Value = serde_json::from_slice(&seen.body).unwrap();
        body["sig"] = Value::from("00".repeat(64));
        seen.body = body.to_string().into_bytes();
    }),
    ("an authorization of another body", "authorization", |r| {
        let seen = &mut r.seen[0];
        let authorization = seen.headers.get_mut("authorization").unwrap();
        *authorization = authorization.replace(BODY_SHA256, &"0".repeat(64));
    }),
];

/// Seconds since 1970, now.
pub(super) fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(since.as_secs()).unwrap()
}

/// `value` as Python's `json.dumps(value)` writes it: `", "` and `": "`
/// between members, every character past ASCII escaped.
fn python_json(value: &Value) -> String {
    match value {
        Value::String(text) => {
            let mut written = String::from('"');
            for unit in text.encode_utf16() {
                match unit {
                    0x22 => written.push_str("\\\""),
                    0x5c => written.push_str("\\\\"),
                    0x0a => written.push_str("\\n"),
                    0x0d => written.push_str("\\r"),
                    0x09 => written.push_str("\\t"),
                    0x20..=0x7e => written.push(char::from(u8::try_from(unit).unwrap())),
                    _ => {
                        let _written = write!(written, "\\u{unit:04x}");
                    }
                }
            }
            written.push('"');
            written
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(python_json).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(members) => {
            let members = members.iter().map(|(name, member)| {
                format!(
                    "{}: {}",
                    python_json(&Value::from(name.as_str())),
                    python_json(member)
                )
            });
            format!("{{{}}}", members.collect::<Vec<_>>().join(", "))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::python_json;

    #[test]
    fn json_is_written_as_python_dumps_it() {
        let value = json!({"error": "caf\u{e9} \u{1f44d}", "codes": [1, null]});
        let written = python_json(&value);
        assert!(
            written.contains("\"error\": \"caf\\u00e9 \\ud83d\\udc4d\""),
            "{written}"
        );
        assert!(written.contains("\"codes\": [1, null]"), "{written}");
    }
}
