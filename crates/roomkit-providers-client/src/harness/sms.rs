//! The replay of an SMS provider's cases (RFC Appendix A.1): what a send
//! case asks of `send`, replayed as every delivery provider's is (the
//! harness's own `delivery` module), and the replay of what its webhook
//! readers make of a payload and its signature check decides
//! ([`webhook`]).
//!
//! A send case's request is what a channel hands `send`: the content of the
//! event the room delivers, the recipient, and the sender, `null` where the
//! channel passes none. Its fixture writes a request's Basic credentials
//! decoded, `Basic <user>:<password>`, the password named `<config key>`:
//! the replay reads the provider's so.

pub mod webhook;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use roomkit_core::model::{EventContent, RoomEvent};
use serde::Deserialize;
use serde_json::Value;

use super::delivery::{self, Given, Kind, event_of, written};
pub use super::delivery::{MEASURES, REFUSED, RESULT, Sent, UNBUILT};
use super::fake::Door;
use super::named::Named;
use super::self_test::Wrong;
use super::{Case, Fixture, Replayed, Replays};

/// The call of a send, `send(event, to, from_)`.
pub const SMS_SEND: &str = "sms_send";

/// What a channel hands an SMS provider's `send`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Asked {
    content: EventContent,
    to: String,
    from_: Option<String>,
}

/// An SMS provider the replay asks to send: its `send(event, to, from_)`,
/// an error standing for what Python's raises.
pub trait Delivers {
    /// The member of the provider's configuration that holds its key, which
    /// its fixture names `<config key>` where a request carries it:
    /// `auth_token`, `api_token`, `api_key`.
    const KEY: &'static str;

    /// Sends `event` to `to`, from `from_`.
    fn delivered<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
        from_: Option<&'a str>,
    ) -> Sent<'a>;
}

/// The send of an SMS provider, as the replay asks it.
struct SmsSend;

impl<P: Delivers + Sync> Kind<P> for SmsSend {
    type Asked = Asked;

    const CALLS: &'static [&'static str] = &[SMS_SEND];

    fn key(case: &Case) -> String {
        let key = case.config.get(P::KEY).and_then(Value::as_str);
        key.unwrap_or_default().to_owned()
    }

    fn sent<'a>(provider: &'a P, asked: &'a Asked) -> Given<'a> {
        written(async move {
            let event = event_of(asked.content.clone());
            provider
                .delivered(&event, &asked.to, asked.from_.as_deref())
                .await
        })
    }
}

/// Replays `case`, a case of `fixture` that calls an SMS provider: as
/// [`replay`](super::replay) for a model's.
pub async fn replay<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    case: &Case,
    door: &Door,
) -> Replayed {
    delivery::replay::<P, SmsSend>(fixture, case, door).await
}

/// Replays every send case of `fixture`, an SMS provider's: how many
/// replayed as Python, and how many are among `named` and differ and do as
/// their entry states. Fails for a case that is neither, and for a named
/// case that replays as Python.
pub async fn replayed_or_named<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    named: &Named,
) -> (usize, usize) {
    delivery::replayed_or_named::<P, SmsSend>(fixture, named).await
}

/// Replays the send case `name` of `fixture`, requires that it is as
/// Python, then requires the replay to refuse each of `wrongs`, with its
/// word in what is said: the self-test of what an SMS replay compares.
pub async fn refuses<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    name: &str,
    wrongs: &[Wrong],
) {
    delivery::refuses::<P, SmsSend>(fixture, name, wrongs).await;
}

/// Basic credentials that are not Python's, for a case whose request
/// carries the configuration's: another password, and credentials sent as
/// the fixture writes them, not encoded.
pub const BASIC: [Wrong; 2] = [
    ("another password", "authorization", |r| {
        let user = r.seen[0].basic("authorization").unwrap();
        let (user, _) = user.split_once(':').unwrap();
        let other = STANDARD.encode(format!("{user}:another-password"));
        r.seen[0]
            .headers
            .insert("authorization".to_owned(), format!("Basic {other}"));
    }),
    ("credentials not encoded", "authorization", |r| {
        let decoded = r.seen[0].basic("authorization").unwrap();
        r.seen[0]
            .headers
            .insert("authorization".to_owned(), format!("Basic {decoded}"));
    }),
];
