//! The replay of a Messenger provider's cases (RFC Appendix A.5): what a
//! case asks of `send`, replayed as every delivery provider's is (the
//! harness's own `delivery` module). Its signature check and its webhook
//! parser are replayed as an SMS provider's are
//! ([`sms::webhook`](super::sms::webhook)).
//!
//! A case's request is what a channel hands `send`: the content of the
//! event the room delivers and the recipient.

use roomkit_core::model::{EventContent, RoomEvent};
use serde::Deserialize;
use serde_json::Value;

use super::delivery::{self, Given, Kind, event_of, written};
pub use super::delivery::{MEASURES, REFUSED, RESULT, Sent, UNBUILT};
use super::fake::Door;
use super::named::Named;
use super::self_test::Wrong;
use super::{Case, Fixture, Replayed, Replays};

/// The call of a send, `send(event, to)`.
pub const MESSENGER_SEND: &str = "messenger_send";

/// What a channel hands a Messenger provider's `send`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Asked {
    content: EventContent,
    to: String,
}

/// A Messenger provider the replay asks to send: its `send(event, to)`, an
/// error standing for what Python's raises.
pub trait Delivers {
    /// The member of the provider's configuration that holds its key, which
    /// its fixture names `<config key>` where a request carries it.
    const KEY: &'static str;

    /// Sends `event` to `to`.
    fn delivered<'a>(&'a self, event: &'a RoomEvent, to: &'a str) -> Sent<'a>;
}

/// The send of a Messenger provider, as the replay asks it.
struct MessengerSend;

impl<P: Delivers + Sync> Kind<P> for MessengerSend {
    type Asked = Asked;

    const CALLS: &'static [&'static str] = &[MESSENGER_SEND];

    fn key(case: &Case) -> String {
        let key = case.config.get(P::KEY).and_then(Value::as_str);
        key.unwrap_or_default().to_owned()
    }

    fn sent<'a>(provider: &'a P, asked: &'a Asked) -> Given<'a> {
        written(async move {
            let event = event_of(asked.content.clone());
            provider.delivered(&event, &asked.to).await
        })
    }
}

/// Replays `case`, a case of `fixture` that calls a Messenger provider: as
/// [`replay`](super::replay) for a model's.
pub async fn replay<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    case: &Case,
    door: &Door,
) -> Replayed {
    delivery::replay::<P, MessengerSend>(fixture, case, door).await
}

/// Replays every case of `fixture`, a Messenger provider's: how many
/// replayed as Python, and how many are among `named` and differ and do as
/// their entry states. Fails for a case that is neither, and for a named
/// case that replays as Python.
pub async fn replayed_or_named<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    named: &Named,
) -> (usize, usize) {
    delivery::replayed_or_named::<P, MessengerSend>(fixture, named).await
}

/// Replays the case `name` of `fixture`, requires that it is as Python,
/// then requires the replay to refuse each of `wrongs`, with its word in
/// what is said: the self-test of what a Messenger replay compares.
pub async fn refuses<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    name: &str,
    wrongs: &[Wrong],
) {
    delivery::refuses::<P, MessengerSend>(fixture, name, wrongs).await;
}
