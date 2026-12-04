//! The replay of an email provider's cases (RFC Appendix A.2): what a case
//! asks of `send`, replayed as every delivery provider's is (the harness's
//! own `delivery` module).
//!
//! A case's request is what a channel hands `send`: the content of the
//! event the room delivers, the recipient, and the sender and the subject,
//! `null` where the channel passes none.

use roomkit_core::model::{EventContent, RoomEvent};
use serde::Deserialize;

use super::delivery::{self, Given, Kind, event_of, written};
pub use super::delivery::{MEASURES, REFUSED, RESULT, Sent, UNBUILT};
use super::fake::Door;
use super::named::Named;
use super::self_test::Wrong;
use super::{Case, Fixture, Replayed, Replays};

/// The call of a send, `send(event, to, from_, subject)`.
pub const EMAIL_SEND: &str = "email_send";

/// What a channel hands an email provider's `send`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Asked {
    content: EventContent,
    to: String,
    from_: Option<String>,
    subject: Option<String>,
}

/// An email provider the replay asks to send: its `send(event, to, from_,
/// subject)`, an error standing for what Python's raises.
pub trait Delivers {
    /// Sends `event` to `to`, from `from_` and under `subject`.
    fn delivered<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
        from_: Option<&'a str>,
        subject: Option<&'a str>,
    ) -> Sent<'a>;
}

/// The send of an email provider, as the replay asks it.
struct EmailSend;

impl<P: Delivers + Sync> Kind<P> for EmailSend {
    type Asked = Asked;

    const CALLS: &'static [&'static str] = &[EMAIL_SEND];

    fn key(case: &Case) -> String {
        case.key()
    }

    fn sent<'a>(provider: &'a P, asked: &'a Asked) -> Given<'a> {
        written(async move {
            let event = event_of(asked.content.clone());
            let (from_, subject) = (asked.from_.as_deref(), asked.subject.as_deref());
            provider.delivered(&event, &asked.to, from_, subject).await
        })
    }
}

/// Replays `case`, a case of `fixture` that calls an email provider: as
/// [`replay`](super::replay) for a model's.
pub async fn replay<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    case: &Case,
    door: &Door,
) -> Replayed {
    delivery::replay::<P, EmailSend>(fixture, case, door).await
}

/// Replays every case of `fixture`, an email provider's: how many replayed
/// as Python, and how many are among `named` and differ and do as their
/// entry states. Fails for a case that is neither, and for a named case
/// that replays as Python.
pub async fn replayed_or_named<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    named: &Named,
) -> (usize, usize) {
    delivery::replayed_or_named::<P, EmailSend>(fixture, named).await
}

/// Replays the email case `name` of `fixture`, requires that it is as
/// Python, then requires the replay to refuse each of `wrongs`, with its
/// word in what is said: the self-test of what an email replay compares.
pub async fn refuses<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    name: &str,
    wrongs: &[Wrong],
) {
    delivery::refuses::<P, EmailSend>(fixture, name, wrongs).await;
}
