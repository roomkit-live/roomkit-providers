//! What the replays of the providers that deliver a room's messages share
//! (RFC Appendix A: an email provider's, [`email`](super::email), an SMS
//! provider's, [`sms`](super::sms), an RCS provider's, [`rcs`](super::rcs)):
//! a case's call asked of the provider, and where what it gave differs from
//! what Python gave.
//!
//! A send case's request is what a channel hands `send`: the content of the
//! event the room delivers and the rest of its arguments, as each kind of
//! provider takes them. What Python gave is what its call returned, as JSON
//! (the `ProviderResult` of a send, an RCS send's `RCSDeliveryResult`, the
//! boolean of a check of a number), or the error it raised, compared as the
//! case's `compare` says, and the measures it wrote on the telemetry its
//! channel handed it. A configuration Python refused is replayed as
//! Python's when the provider is not built and Python's words of the
//! refusal hold the provider's.

use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use roomkit::telemetry::{MockTelemetryProvider, TelemetryProvider, with_telemetry};
use roomkit_ai::ProviderError;
use roomkit_core::model::{
    ChannelId, ChannelType, EventContent, EventSource, ProviderResult, RoomEvent, RoomId,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::compare::{differences, result_differs};
use super::fake::Door;
use super::named::{Does, Entry, Instead, Named};
use super::self_test::Wrong;
use super::{Called, Caller, Case, Fixture, Outcome, Replayed, Replays, judged, reply_of, served};

/// Why a delivery provider's send whose connection is refused says otherwise
/// than Python's result.
const REFUSED_AS_CLOSED: &str = "The fake serves a refused connection as one it closes once \
     the request is read, the request Python's fake saw being seen: the provider says what \
     httpx says of that, \"Server disconnected without sending a response.\". Python's \
     result says \"All connection attempts failed\", which the provider says of a connection \
     the system refuses (the client's test of transport failures, RMK-2469).";

/// The case `refused` of a delivery provider's fixture, named: one request,
/// a failed result in httpx's words of a connection closed before its
/// answer, for the reason `REFUSED_AS_CLOSED` gives.
pub const REFUSED: Entry = (
    "refused",
    REFUSED_AS_CLOSED,
    &["the result"],
    Instead {
        requests: 1,
        does: Does::Delivers(
            false,
            Some("Server disconnected without sending a response."),
        ),
    },
);

/// A future of what a send gave.
pub type Sent<'a> =
    Pin<Box<dyn Future<Output = Result<ProviderResult, ProviderError>> + Send + 'a>>;

/// A future of what a provider's call gave, as JSON.
pub(super) type Given<'a> = Pin<Box<dyn Future<Output = Result<Value, ProviderError>> + Send + 'a>>;

/// One kind of delivery provider, as the replay asks it: what its fixture
/// writes of a call's request, and how the provider `P` is asked it.
pub(super) trait Kind<P>: Send + Sync {
    /// What the call is handed, as the fixture writes it.
    type Asked: DeserializeOwned + Send + Sync;

    /// The calls the cases of the kind make.
    const CALLS: &'static [&'static str];

    /// The key of `case`'s configuration: what its fixture names
    /// `<config key>` in a request's headers.
    fn key(case: &Case) -> String;

    /// The provider's call of `asked`: for a send, of the event it delivers
    /// ([`event_of`]) and the rest of its arguments.
    fn sent<'a>(provider: &'a P, asked: &'a Self::Asked) -> Given<'a>;
}

/// What `sent` gives, as JSON.
pub(super) fn written<'a, T: Serialize>(
    sent: impl Future<Output = Result<T, ProviderError>> + Send + 'a,
) -> Given<'a> {
    Box::pin(async move {
        let given = sent.await?;
        Ok(serde_json::to_value(given).expect("a result is written as JSON"))
    })
}

/// The event a room delivers to a transport channel, as the capture builds
/// it: an agent's message of `content` in `room-1`.
pub(super) fn event_of(content: EventContent) -> RoomEvent {
    let source = EventSource::new(ChannelId::new("agent").unwrap(), ChannelType::AI);
    RoomEvent::new(RoomId::new("room-1").unwrap(), source, content)
}

/// A provider's send of a case's request, of the kind `K`.
struct Sends<K: Kind<P>, P>(K::Asked, PhantomData<fn(&P)>);

impl<P: Replays + Sync, K: Kind<P>> Caller<P> for Sends<K, P> {
    fn call<'a>(&'a self, provider: &'a P, case: &'a Case, _given: &'a Mutex<usize>) -> Called<'a> {
        let asked = &self.0;
        let known = K::CALLS.contains(&case.call.as_str());
        assert!(known, "{}: an unknown call", case.name);
        Box::pin(async move {
            // The call runs under a telemetry of its own, as Python's runs
            // with the one its channel hands it.
            let telemetry = Arc::new(MockTelemetryProvider::default());
            let handed: Arc<dyn TelemetryProvider> =
                Arc::<MockTelemetryProvider>::clone(&telemetry);
            let given = with_telemetry(handed, K::sent(provider, asked)).await;
            Outcome::Delivery(given, measures_of(&telemetry))
        })
    }
}

/// Replays `case`, a case of `fixture` that calls a provider of the kind
/// `K`: as [`replay`](super::replay) for a model's.
pub(super) async fn replay<P: Replays + Sync, K: Kind<P>>(
    fixture: &Fixture,
    case: &Case,
    door: &Door,
) -> Replayed {
    let mut replayed = Replayed::of(case);
    replayed.key = K::key(case);
    let asked = match serde_json::from_value::<K::Asked>(case.request.clone()) {
        Ok(asked) => asked,
        Err(error) => {
            replayed.unread = Some(error.to_string());
            return replayed;
        }
    };
    let sends = Sends::<K, P>(asked, PhantomData);
    served::<P, _>(fixture, case, door, &reply_of, replayed, &sends).await
}

/// Replays every case of `fixture`, a provider's of the kind `K`: how many
/// replayed as Python, and how many are among `named` and differ and do as
/// their entry states. Fails for a case that is neither, and for a named
/// case that replays as Python.
pub(super) async fn replayed_or_named<P: Replays + Sync, K: Kind<P>>(
    fixture: &Fixture,
    named: &Named,
) -> (usize, usize) {
    let named = named.stated();
    let (mut as_python, mut otherwise, mut failures) = (0, 0, Vec::new());
    let door = Door::open().await;
    for case in &fixture.cases {
        let replayed = replay::<P, K>(fixture, case, &door).await;
        match judged::<P>(case, named.get(case.name.as_str()), &replayed) {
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
/// what is said: the self-test of what a delivery's replay compares.
pub(super) async fn refuses<P: Replays + Sync, K: Kind<P>>(
    fixture: &Fixture,
    name: &str,
    wrongs: &[Wrong],
) {
    let case = fixture.case(name);
    let door = Door::open().await;
    for (what, word, wrong) in wrongs {
        let mut replayed = replay::<P, K>(fixture, case, &door).await;
        assert_eq!(differences(case, &replayed), Vec::<String>::new(), "{name}");
        wrong(&mut replayed);
        let found = differences(case, &replayed);
        let said = found.iter().any(|difference| difference.contains(word));
        assert!(said, "{name}, {what}: {found:?}");
    }
}

/// Whether the provider, not built, refused the configuration Python
/// refused, in Python's words: the whole message of the `ValueError` its
/// validator raised, as pydantic's refusal writes it between `Value error, `
/// and the error's type; the whole message of pydantic's refusal of a
/// value its `Literal` member does not name (`literal_error`); or, for a
/// member the configuration lacks, serde's words of it
/// (``missing field `name` ``) where pydantic's name the same member, on
/// its line, as `Field required`.
pub(super) fn refused_as_python(case: &Case, unbuilt: &ProviderError) -> bool {
    let compare = case.compare.as_ref();
    let configuration = compare.is_some_and(|compare| compare.message == "configuration");
    let failure = case.expected.error.as_ref();
    let text = failure.and_then(|failure| failure.text.as_deref());
    let written = format!("Value error, {} [type=value_error", unbuilt.message);
    let literal = format!("  {} [type=literal_error", unbuilt.message);
    let said = |text: &str| {
        text.contains(&written)
            || text.contains(&literal)
            || lacking_as_python(text, &unbuilt.message)
    };
    configuration
        && case.exchanges.is_empty()
        && !unbuilt.message.is_empty()
        && text.is_some_and(said)
}

/// Whether `said`, serde's words of a member a configuration lacks, refuse
/// what `text`, pydantic's words of its refusal, does: the same member.
fn lacking_as_python(text: &str, said: &str) -> bool {
    let member = said.strip_prefix("missing field `");
    let Some(member) = member.and_then(|rest| rest.strip_suffix('`')) else {
        return false;
    };
    text.contains(&format!("\n{member}\n  Field required [type=missing"))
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

/// Where what a delivery provider's call gave differs from what Python
/// gave: its result, or its failure, and the measures it wrote.
pub(super) fn differs(
    case: &Case,
    given: &Result<Value, ProviderError>,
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
            // A delivery case that fails states that no provider reproduces
            // Python's error: the replay compares no attribute of one.
            assert!(
                compare.is_some_and(|compare| compare.exactly.is_empty()),
                "{}: a delivery case that fails states that no provider reproduces its \
                 error, with a compare whose exactly is empty",
                case.name
            );
            found.push(format!("a {} no provider reproduces", failure.class));
        }
    }
}

/// The result a replayed delivery case gave, as JSON.
pub(super) fn result_mut(replayed: &mut Replayed) -> &mut Value {
    match replayed.outcome.as_mut() {
        Some(Outcome::Delivery(Ok(result), _)) => result,
        other => panic!("no result: {other:?}"),
    }
}

/// The measures a replayed delivery case's send wrote.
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

/// The refusal of a replayed delivery case whose provider was not built.
fn unbuilt_mut(replayed: &mut Replayed) -> &mut ProviderError {
    replayed
        .unbuilt
        .as_mut()
        .expect("the provider is not built")
}

/// Results that are not Python's: another error, a delivery that is none,
/// another id, a failure declared retryable otherwise (RFC §5.13).
pub const RESULT: [Wrong; 4] = [
    ("another error", "the result", |r| {
        result_mut(r)["error"] = Value::from("another");
    }),
    ("delivered otherwise", "the result", |r| {
        let result = result_mut(r);
        result["success"] = Value::from(result["success"] != Value::Bool(true));
    }),
    ("another id", "the result", |r| {
        result_mut(r)["provider_message_id"] = Value::from("another");
    }),
    ("declared retryable otherwise", "the result", |r| {
        let metadata = &mut result_mut(r)["metadata"];
        let retryable = metadata.get("retryable") != Some(&Value::Bool(true));
        metadata["retryable"] = Value::from(retryable);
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
