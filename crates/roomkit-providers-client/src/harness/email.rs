//! The replay of an email provider's cases (RFC Appendix A.2): what a case
//! asks of `send`, and where what the provider gave differs from what
//! Python gave.
//!
//! A case's request is what a channel hands `send`: the content of the
//! event the room delivers, the recipient, and the sender and the subject,
//! `null` where the channel passes none. What Python gave is the
//! `ProviderResult` its `send` returned, or the error it raised, compared
//! as the case's `compare` says. A configuration Python refused is replayed
//! as Python's when the provider is not built and Python's words of the
//! refusal hold the provider's.

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use std::sync::Arc;

use roomkit::telemetry::{MockTelemetryProvider, TelemetryProvider, with_telemetry};
use roomkit_ai::ProviderError;
use roomkit_core::model::{
    ChannelId, ChannelType, EventContent, EventSource, ProviderResult, RoomEvent, RoomId,
};
use serde::Deserialize;
use serde_json::Value;

use super::compare::{differences, result_differs};
use super::fake::Door;
use super::named::Named;
use super::self_test::Wrong;
use super::{Called, Caller, Case, Fixture, Outcome, Replayed, Replays, judged, reply_of, served};

/// The call of a send, `send(event, to, from_, subject)`.
pub const EMAIL_SEND: &str = "email_send";

/// What a channel hands an email provider's `send`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    content: EventContent,
    to: String,
    from_: Option<String>,
    subject: Option<String>,
}

/// A future of what a send gave.
pub type Sent<'a> =
    Pin<Box<dyn Future<Output = Result<ProviderResult, ProviderError>> + Send + 'a>>;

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

/// The event a room delivers to an email channel, as the capture builds
/// it: an agent's message of `content` in `room-1`.
fn event_of(content: EventContent) -> RoomEvent {
    let source = EventSource::new(ChannelId::new("agent").unwrap(), ChannelType::AI);
    RoomEvent::new(RoomId::new("room-1").unwrap(), source, content)
}

/// An email provider's send of a case's request.
struct EmailCalls(Asked);

impl<P: Replays + Delivers + Sync> Caller<P> for EmailCalls {
    fn call<'a>(&'a self, provider: &'a P, case: &'a Case, _given: &'a Mutex<usize>) -> Called<'a> {
        let asked = &self.0;
        assert_eq!(case.call, EMAIL_SEND, "{}: an unknown call", case.name);
        Box::pin(async move {
            let event = event_of(asked.content.clone());
            let (from_, subject) = (asked.from_.as_deref(), asked.subject.as_deref());
            // The send runs under a telemetry of its own, as Python's runs
            // with the one its channel hands it.
            let telemetry = Arc::new(MockTelemetryProvider::default());
            let handed: Arc<dyn TelemetryProvider> =
                Arc::<MockTelemetryProvider>::clone(&telemetry);
            let sending = provider.delivered(&event, &asked.to, from_, subject);
            let given = with_telemetry(handed, sending).await;
            Outcome::Delivery(given, measures_of(&telemetry))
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
    let mut replayed = Replayed::of(case);
    let asked = match serde_json::from_value::<Asked>(case.request.clone()) {
        Ok(asked) => asked,
        Err(error) => {
            replayed.unread = Some(error.to_string());
            return replayed;
        }
    };
    served::<P, _>(fixture, case, door, &reply_of, replayed, &EmailCalls(asked)).await
}

/// Replays every case of `fixture`, an email provider's: how many replayed
/// as Python, and how many are among `named` and differ and do as their
/// entry states. Fails for a case that is neither, and for a named case
/// that replays as Python.
pub async fn replayed_or_named<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    named: &Named,
) -> (usize, usize) {
    let named = named.stated();
    let (mut as_python, mut otherwise, mut failures) = (0, 0, Vec::new());
    let door = Door::open().await;
    for case in &fixture.cases {
        let replayed = replay::<P>(fixture, case, &door).await;
        match judged::<P>(case, named.get(case.name.as_str()), &replayed) {
            Ok(true) => as_python += 1,
            Ok(false) => otherwise += 1,
            Err(wrong) => failures.push(format!("{}: {wrong}", case.name)),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    (as_python, otherwise)
}

/// Whether the provider, not built, refused the configuration Python
/// refused, in Python's words: the whole message of the `ValueError` its
/// validator raised, as pydantic's refusal writes it between `Value error, `
/// and the error's type.
pub(super) fn refused_as_python(case: &Case, unbuilt: &ProviderError) -> bool {
    let compare = case.compare.as_ref();
    let configuration = compare.is_some_and(|compare| compare.message == "configuration");
    let failure = case.expected.error.as_ref();
    let text = failure.and_then(|failure| failure.text.as_deref());
    let written = format!("Value error, {} [type=value_error", unbuilt.message);
    configuration
        && case.exchanges.is_empty()
        && !unbuilt.message.is_empty()
        && text.is_some_and(|text| text.contains(&written))
}

/// The measures `telemetry` was handed, as the fixture writes Python's:
/// each one's name, unit and attributes, its value left out.
fn measures_of(telemetry: &MockTelemetryProvider) -> Vec<Value> {
    let metrics = telemetry.metrics().into_iter();
    let written = metrics.map(|(name, _, unit, attributes)| {
        serde_json::json!({ "name": name, "unit": unit, "attributes": attributes })
    });
    written.collect()
}

/// Where what an email provider's send gave differs from what Python gave:
/// its result, or its failure, and the measures it wrote.
pub(super) fn differs(
    case: &Case,
    given: &Result<ProviderResult, ProviderError>,
    measures: &[Value],
    found: &mut Vec<String>,
) {
    let expected = case.expected.measures.clone().map(Value::Array);
    result_differs(case, "the measures", expected.as_ref(), &measures, found);
    let failure = case.expected.error.as_ref();
    match (given, failure) {
        (Ok(result), None) => {
            let expected = case.expected.result.as_ref();
            result_differs(case, "the result", expected, result, found);
        }
        (Ok(result), Some(failure)) => {
            found.push(format!(
                "a result where Python fails: {result:?}, not {}",
                failure.class
            ));
        }
        (Err(error), None) => found.push(format!("a failure where Python answers: {error:?}")),
        (Err(_), Some(failure)) => {
            let compare = case.compare.as_ref();
            // An email case states that no provider reproduces Python's
            // error: the replay compares no attribute of one.
            assert!(
                compare.is_some_and(|compare| compare.exactly.is_empty()),
                "{}: an email case that fails states that no provider reproduces its \
                 error, with a compare whose exactly is empty",
                case.name
            );
            found.push(format!("a {} no provider reproduces", failure.class));
        }
    }
}

/// Replays the email case `name` of `fixture`, requires that it is as
/// Python, then requires the replay to refuse each of `wrongs`, with its
/// word in what is said: the self-test of what an email replay compares.
pub async fn refuses<P: Replays + Delivers + Sync>(
    fixture: &Fixture,
    name: &str,
    wrongs: &[Wrong],
) {
    let case = fixture.case(name);
    let door = Door::open().await;
    for (what, word, wrong) in wrongs {
        let mut replayed = replay::<P>(fixture, case, &door).await;
        assert_eq!(differences(case, &replayed), Vec::<String>::new(), "{name}");
        wrong(&mut replayed);
        let found = differences(case, &replayed);
        let said = found.iter().any(|difference| difference.contains(word));
        assert!(said, "{name}, {what}: {found:?}");
    }
}

/// The result a replayed email case gave.
fn result_mut(replayed: &mut Replayed) -> &mut ProviderResult {
    match replayed.outcome.as_mut() {
        Some(Outcome::Delivery(Ok(result), _)) => result,
        other => panic!("no result: {other:?}"),
    }
}

/// The measures a replayed email case's send wrote.
fn measures_mut(replayed: &mut Replayed) -> &mut Vec<Value> {
    match replayed.outcome.as_mut() {
        Some(Outcome::Delivery(_, measures)) => measures,
        other => panic!("no send: {other:?}"),
    }
}

/// Measures that are not Python's: one less, one more, another provider.
pub const MEASURES: [Wrong; 3] = [
    ("a measure less", "the measures", |r| {
        measures_mut(r).pop();
    }),
    ("a measure more", "the measures", |r| {
        let measure =
            serde_json::json!({"name": "roomkit.delivery.send_ms", "unit": "ms", "attributes": {}});
        measures_mut(r).push(measure);
    }),
    ("another provider", "the measures", |r| {
        measures_mut(r)[0]["attributes"]["provider"] = Value::from("another");
    }),
];

/// The refusal of a replayed email case whose provider was not built.
fn unbuilt_mut(replayed: &mut Replayed) -> &mut ProviderError {
    replayed
        .unbuilt
        .as_mut()
        .expect("the provider is not built")
}

/// Results that are not Python's: another error, a delivery that is none,
/// another id.
pub const RESULT: [Wrong; 3] = [
    ("another error", "the result", |r| {
        result_mut(r).error = Some("another".to_owned());
    }),
    ("delivered otherwise", "the result", |r| {
        let result = result_mut(r);
        result.success = !result.success;
    }),
    ("another id", "the result", |r| {
        result_mut(r).provider_message_id = Some("another".to_owned());
    }),
];

/// A configuration refused in words that are not Python's whole: cut
/// short, or none.
pub const UNBUILT: [Wrong; 2] = [
    ("a refusal cut short", "the provider is not built", |r| {
        let refusal = unbuilt_mut(r);
        let half = refusal.message.chars().count() / 2;
        refusal.message = refusal.message.chars().take(half).collect();
    }),
    ("a refusal of no words", "the provider is not built", |r| {
        unbuilt_mut(r).message.clear();
    }),
];
