//! Where a replayed case differs from what Python did of it.

use std::collections::BTreeMap;
use std::error::Error as _;

use roomkit_ai::{ProviderError, ResponseSchemaError};
use roomkit_providers_python_forms::Form;
use serde::Serialize;
use serde_json::Value;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::fake::Seen;
use super::{Case, Failure, Outcome, Replayed, Sent, Wait};
use crate::multipart;

/// The body of the request `seen`, as the fixture writes the one Python
/// sent: JSON; where the fixture writes a form (`{"form": [[name, value],
/// ...]}`), its pairs decoded, in order; where it writes a multipart body
/// (`{"multipart": [part, ...]}`), its parts read with the boundary `seen`
/// names, in order.
fn read_body(seen: &Seen, sent: Option<&Value>) -> Option<Value> {
    let written = |kind: &str| sent.and_then(|sent| sent.get(kind)).is_some();
    if written("multipart") {
        let content_type = seen.headers.get("content-type")?;
        let parts = multipart::parsed(&seen.body, content_type)?;
        let parts: Vec<Value> = parts.iter().map(part_written).collect();
        return Some(serde_json::json!({ "multipart": parts }));
    }
    if !written("form") {
        return serde_json::from_slice::<Value>(&seen.body).ok();
    }
    let pairs = url::form_urlencoded::parse(&seen.body).map(|(name, value)| {
        Value::Array(vec![name.into_owned().into(), value.into_owned().into()])
    });
    Some(serde_json::json!({"form": pairs.collect::<Vec<_>>()}))
}

/// A part of a multipart body as the fixture writes it, its members in the
/// fixture's order, each name and media type as written: a file's name,
/// file name, media type (null where it has none) and bytes (base64); a
/// field's name, its media type where it has one, and its text.
fn part_written(part: &multipart::Written) -> Value {
    let mut written = serde_json::Map::new();
    written.insert("name".to_owned(), part.name.clone().into());
    if let Some(filename) = &part.filename {
        written.insert("filename".to_owned(), filename.as_str().into());
        written.insert("content_type".to_owned(), part.content_type.clone().into());
        written.insert("base64".to_owned(), STANDARD.encode(&part.data).into());
        return Value::Object(written);
    }
    if let Some(content_type) = &part.content_type {
        written.insert("content_type".to_owned(), content_type.as_str().into());
    }
    let text = String::from_utf8_lossy(&part.data);
    written.insert("text".to_owned(), text.into_owned().into());
    Value::Object(written)
}

/// What a fixture writes in place of a nonce Python drew: a number of 64
/// random bits, in its decimal digits, which no replay draws again.
const NONCE: &str = "<nonce>";

/// The nonces of a case's messages, each the decimal digits of a number of
/// 64 bits: a message sent again carries the nonce it was sent with, and a
/// message sent after one Discord took (a composite's next part) carries
/// one drawn anew, which Discord would otherwise answer with the message it
/// took (`enforce_nonce`).
#[derive(Default)]
struct Nonces {
    /// The nonce of the message being sent: the first seen since the last
    /// one Discord took.
    current: Option<String>,
    /// The nonces of the messages Discord took.
    taken: Vec<String>,
}

impl Nonces {
    /// Whether `nonce` is the one of the message being sent, which the
    /// first seen of it is where it was drawn anew.
    fn carried(&mut self, nonce: &str) -> bool {
        if let Some(current) = &self.current {
            return current == nonce;
        }
        if self.taken.iter().any(|taken| taken == nonce) {
            return false;
        }
        self.current = Some(nonce.to_owned());
        true
    }

    /// Discord took the message being sent: the next one is drawn anew.
    fn sent(&mut self) {
        self.taken.extend(self.current.take());
    }
}

/// Writes [`NONCE`] into `given`, a body the provider sent, wherever
/// `expected`, the body Python sent, writes it and `given` holds the
/// message's nonce in its place ([`Nonces`]). A text that holds one, as a
/// multipart's `payload_json` part, is compared around it. Anything else is
/// left as sent, and compared as it is.
fn name_nonces(expected: &Value, given: &mut Value, nonces: &mut Nonces) {
    match (expected, given) {
        (Value::String(expected), Value::String(given)) => {
            if !expected.contains(NONCE) {
                return;
            }
            let drawn = drawn_where_named(expected, given);
            if drawn.is_some_and(|drawn| drawn.iter().all(|nonce| nonces.carried(nonce))) {
                given.clone_from(expected);
            }
        }
        (Value::Array(expected), Value::Array(given)) => {
            for (expected, given) in expected.iter().zip(given) {
                name_nonces(expected, given, nonces);
            }
        }
        (Value::Object(expected), Value::Object(given)) => {
            for (name, expected) in expected {
                if let Some(given) = given.get_mut(name) {
                    name_nonces(expected, given, nonces);
                }
            }
        }
        _ => {}
    }
}

/// The nonces drawn in `given` where `expected` names one ([`NONCE`]),
/// where `given` is `expected` but for them: each piece between two the
/// same, each nonce the decimal digits of a number of 64 bits, with no
/// leading zero.
fn drawn_where_named<'a>(expected: &str, given: &'a str) -> Option<Vec<&'a str>> {
    let mut pieces = expected.split(NONCE);
    let first = pieces.next().unwrap_or_default();
    let mut rest = given.strip_prefix(first)?;
    let mut nonces = Vec::new();
    for piece in pieces {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let (drawn, after) = rest.split_at(digits);
        let number = drawn.parse::<u64>().is_ok() && !(drawn.len() > 1 && drawn.starts_with('0'));
        rest = after.strip_prefix(piece).filter(|_| number)?;
        nonces.push(drawn);
    }
    rest.is_empty().then_some(nonces)
}

/// Where the requests the provider sent differ from Python's.
fn requests_differ(case: &Case, replayed: &Replayed, found: &mut Vec<String>) {
    // A connection refused carries no request: a case refused throughout
    // has none to compare.
    let sent = if case.refused_throughout() {
        0
    } else {
        case.exchanges.len()
    };
    if replayed.seen.len() != sent {
        found.push(format!(
            "{} requests sent, where Python sent {sent}",
            replayed.seen.len(),
        ));
    }
    let mut nonces = Nonces::default();
    for (at, (seen, exchange)) in replayed.seen.iter().zip(&case.exchanges).enumerate() {
        let sent = &exchange.request;
        let url = reqwest::Url::parse(&sent.url).unwrap();
        // The path and the query: httpx writes a URL's fragment in what it
        // records, and no client sends one.
        let target = &url[url::Position::BeforePath..url::Position::AfterQuery];
        if (seen.method.as_str(), seen.target.as_str()) != (sent.method.as_str(), target) {
            found.push(format!("request {at}: {} {}", seen.method, seen.target));
        }
        let mut body = read_body(seen, sent.body.as_ref());
        if let (Some(body), Some(sent)) = (body.as_mut(), sent.body.as_ref()) {
            name_nonces(sent, body, &mut nonces);
        }
        if exchange
            .response
            .status
            .is_some_and(|status| (200..300).contains(&status))
        {
            nonces.sent();
        }
        let written = |body: Option<&Value>| body.map(Value::to_string);
        if written(body.as_ref()) != written(sent.body.as_ref()) {
            found.push(format!(
                "request {at}: its body is {:?}",
                written(body.as_ref())
            ));
        }
        headers_differ(at, seen, sent, replayed, found);
        // The answer was served cut as the case records it: a stream read
        // by read, anything else whole.
        let recorded = exchange.response.chunks.as_ref();
        let reads = recorded.map_or(0, |chunks| {
            let read = chunks.iter().filter(|chunk| !chunk.bytes().is_empty());
            read.count()
        });
        if seen.reads != reads {
            found.push(format!(
                "request {at}: its answer was served in {} reads, where the case records {reads}",
                seen.reads
            ));
        }
        // The timeouts are the ones the client was built with, or the ones
        // of the other client the provider sends that path through: the
        // longest start of the path the provider names.
        let path = seen.target.split('?').next().unwrap_or_default();
        let other = replayed
            .timeouts_by_path
            .iter()
            .filter(|(start, _)| path.starts_with(start))
            .max_by_key(|(start, _)| start.len());
        let timeouts = other.map(|(_, timeouts)| *timeouts).or(replayed.timeouts);
        let built = timeouts.map(|timeouts| {
            let seconds = [("connect", timeouts.connect()), ("read", timeouts.read())];
            seconds.map(|(name, timeout)| (name, timeout.as_secs_f64()))
        });
        for (name, timeout) in built.into_iter().flatten() {
            if sent.timeouts.get(name) != Some(&timeout) {
                found.push(format!("request {at}: the {name} timeout is {timeout} s"));
            }
        }
    }
}

/// The headers a client writes by itself for the transport, beside those
/// the provider decides: any other header the fixture does not record is
/// one the provider must not send.
const TRANSPORT_HEADERS: [&str; 2] = ["host", "content-length"];

/// The content type of a multipart body, as the fixture writes it.
const MULTIPART: &str = "multipart/form-data";

/// The header a client names itself in.
const USER_AGENT: &str = "user-agent";

/// The scheme of Basic credentials, as a header writes it before them.
const BASIC: &str = "Basic ";

/// Whether a header's value, as a fixture records it, writes Basic
/// credentials decoded, `Basic <user>:<password>`, as an SMS fixture does:
/// a colon, which no base64 holds, follows the scheme. Such a header is
/// compared with what the provider's credentials decode to.
fn written_decoded(value: &str) -> bool {
    value
        .strip_prefix(BASIC)
        .is_some_and(|credentials| credentials.contains(':'))
}

/// Where the headers of the request `seen`, the one at `at`, differ from
/// those Python `sent`: each recorded header as Python sent it, or absent
/// where Python sent none, no header twice, and no other header than the
/// transport's own. A recorded header names the key it carried, the
/// configuration's or the request's, where `replayed` holds it; one that
/// writes Basic credentials decoded is compared decoded
/// ([`written_decoded`]).
///
/// The `User-Agent` is the one header compared otherwise. A fixture leaves
/// out the one Python's SDK writes, so no case records it but one whose
/// configuration sets it, which is compared as any header. On every other
/// request the provider must name its client, and nothing else
/// ([`USER_AGENT`](crate::USER_AGENT)).
fn headers_differ(
    at: usize,
    seen: &Seen,
    sent: &Sent,
    replayed: &Replayed,
    found: &mut Vec<String>,
) {
    let own_agent = !sent.headers.contains_key(USER_AGENT);
    let agent = seen.headers.get(USER_AGENT);
    if own_agent && agent.map(String::as_str) != Some(crate::USER_AGENT) {
        found.push(format!("request {at}: {USER_AGENT} is {agent:?}"));
    }
    let keyed = |value: &String| {
        let value = value.replace("<config key>", &replayed.key);
        match &replayed.request_key {
            Some(key) => value.replace("<request key>", key),
            None => value,
        }
    };
    for (name, value) in &sent.headers {
        let expected = value.as_ref().map(keyed);
        // A multipart body's boundary is drawn at random: the fixture
        // writes its content type without it.
        let without_boundary = |given: &String| match given.split_once(';') {
            Some((kind, _)) if expected.as_deref() == Some(MULTIPART) => kind.to_owned(),
            _ => given.clone(),
        };
        let given = if expected.as_deref().is_some_and(written_decoded) {
            seen.basic(name).map(|decoded| format!("{BASIC}{decoded}"))
        } else {
            seen.headers.get(name).map(without_boundary)
        };
        if given != expected {
            found.push(format!(
                "request {at}: {name} is {:?}",
                seen.headers.get(name)
            ));
        }
    }
    for (name, _) in &seen.lines {
        let times = seen.lines.iter().filter(|(other, _)| other == name).count();
        if times != 1 {
            found.push(format!("request {at}: {name} is sent {times} times"));
        }
        let own = TRANSPORT_HEADERS.contains(&name.as_str()) || name == USER_AGENT;
        if !sent.headers.contains_key(name) && !own {
            found.push(format!(
                "request {at}: {name} is sent, which Python does not send"
            ));
        }
    }
}

/// The waits a fixture says it read from the answer, its headers (a
/// `retry-after`, a bucket's reset) or its body (Discord's `retry_after`):
/// the provider reads the same, exactly.
const EXACT_WAITS: [&str; 2] = ["the answer's headers", "the answer's body"];

/// Where the waits the provider took between its tries differ from the
/// SDK's: one read from the answer is exact, a backoff is within a quarter
/// below what the fixture writes.
fn waits_differ(case: &Case, replayed: &Replayed, found: &mut Vec<String>) {
    let expected: Vec<&Wait> = case
        .exchanges
        .iter()
        .filter_map(|e| e.wait.as_ref())
        .collect();
    if expected.len() != replayed.waits.len() {
        found.push(format!(
            "{} waits, where Python took {}",
            replayed.waits.len(),
            expected.len()
        ));
    }
    for (taken, wait) in replayed.waits.iter().zip(expected) {
        let (least, most) = if EXACT_WAITS.contains(&wait.from.as_str()) {
            (wait.seconds, wait.seconds)
        } else {
            (wait.seconds * 0.75, wait.seconds)
        };
        if *taken < least - 1e-6 || *taken > most + 1e-6 {
            found.push(format!(
                "a wait of {taken} s, where Python took {} s",
                wait.seconds
            ));
        }
    }
}

/// Whether `given` has the shape of an id Python minted as `minted`:
/// `call_<name>_<12 hexadecimal digits>`, for the same name.
fn shaped_as(given: &str, minted: &str) -> bool {
    let (name, drawn) = given.rsplit_once('_').unwrap_or_default();
    let shaped = drawn.len() == 12 && drawn.bytes().all(|byte| byte.is_ascii_hexdigit());
    shaped
        && minted
            .rsplit_once('_')
            .is_some_and(|(expected, _)| expected == name)
}

/// Writes into `given` the ids Python minted, where `given` holds an id of
/// the same shape in the same place: such an id is random, so its shape is
/// compared, and that the items of one call share one id, not its value.
/// `held` keeps, for each id Python minted, the id of the provider that
/// stands for it.
fn name_minted_ids(
    case: &Case,
    expected: &Value,
    given: &mut Value,
    held: &mut BTreeMap<String, String>,
) {
    match (expected, given) {
        (Value::Array(expected), Value::Array(given)) => {
            for (expected, given) in expected.iter().zip(given) {
                name_minted_ids(case, expected, given, held);
            }
        }
        (Value::Object(expected), Value::Object(given)) => {
            for (name, expected) in expected {
                let Some(given) = given.get_mut(name) else {
                    continue;
                };
                let minted = expected.as_str().filter(|id| {
                    name == "id" && case.minted_call_ids.iter().any(|minted| minted == id)
                });
                let (Some(minted), Some(id)) = (minted, given.as_str().map(str::to_owned)) else {
                    name_minted_ids(case, expected, given, held);
                    continue;
                };
                // One id of the provider's stands for one of Python's, and
                // for no other.
                let stands = held.entry(minted.to_owned()).or_insert_with(|| id.clone());
                let one_for_one = *stands == id
                    && held
                        .iter()
                        .all(|(other, given)| other == minted || *given != id);
                if shaped_as(&id, minted) && one_for_one {
                    *given = minted.into();
                }
            }
        }
        _ => {}
    }
}

/// Where what the provider gave differs from what Python gave: `given`
/// against `expected`, as texts, so that the members come in the same order
/// too.
pub(super) fn result_differs<T: Serialize>(
    case: &Case,
    what: &str,
    expected: Option<&Value>,
    given: &T,
    found: &mut Vec<String>,
) {
    let mut given = serde_json::to_value(given).unwrap();
    let Some(expected) = expected else {
        return found.push(format!("{what} where Python gives none: {given}"));
    };
    name_minted_ids(case, expected, &mut given, &mut BTreeMap::new());
    let (given, expected) = (given.to_string(), expected.to_string());
    if given != expected {
        found.push(format!("{what}: {given}"));
    }
}

/// Where the failure of the provider differs from Python's, by what the
/// case says a replay reproduces.
fn failure_differs(case: &Case, failure: &Failure, error: &ProviderError, found: &mut Vec<String>) {
    let Some(compare) = &case.compare else {
        return found.push("a failure with no rule to compare it".to_owned());
    };
    if compare.exactly.is_empty() {
        return found.push(format!("a {} no provider reproduces", failure.class));
    }
    let schema = error
        .source()
        .and_then(|source| source.downcast_ref::<ResponseSchemaError>());
    for attribute in &compare.exactly {
        let same = match attribute.as_str() {
            "class" => (failure.class == "ResponseSchemaError") == schema.is_some(),
            "status_code" => failure.status_code == error.status_code,
            "retryable" => failure.retryable == Some(error.retryable),
            "provider" => failure.provider.as_deref() == Some(error.provider.as_str()),
            "context_overflow" => failure.context_overflow == error.context_overflow,
            "before_request" => failure.before_request == Some(error.before_request),
            "reason" => failure.reason.as_deref() == schema.map(|schema| schema.reason.as_str()),
            // What a stream gave before it failed is compared with its items.
            "events" | "text" => true,
            other => panic!("{}: {other} is not compared", case.name),
        };
        if !same {
            found.push(format!("the failure's {attribute} differs: {error:?}"));
        }
    }
    let compared = matches!(compare.message.as_str(), "roomkit" | "server");
    if compared && error.message != failure.message {
        found.push(format!("the failure says {:?}", error.message));
    }
}

/// Where the end of a call differs from Python's: its failure, or none.
fn end_differs(case: &Case, error: Option<&ProviderError>, found: &mut Vec<String>) {
    match (error, &case.expected.error) {
        (Some(error), Some(failure)) => failure_differs(case, failure, error, found),
        (Some(error), None) => found.push(format!("a failure where Python answers: {error:?}")),
        (None, Some(failure)) => {
            found.push(format!("an answer where Python fails: {}", failure.message));
        }
        (None, None) => {}
    }
}

/// Every way `replayed` differs from what Python did of `case`; none when
/// the provider replays the case as Python.
pub(super) fn differences(case: &Case, replayed: &Replayed) -> Vec<String> {
    let mut found = Vec::new();
    if let Some(unread) = &replayed.unread {
        found.push(format!("the request is not read: {unread}"));
        return found;
    }
    if let Some(unbuilt) = &replayed.unbuilt {
        if !super::delivery::refused_as_python(case, unbuilt) {
            found.push(format!("the provider is not built: {}", unbuilt.message));
        }
        return found;
    }
    requests_differ(case, replayed, &mut found);
    waits_differ(case, replayed, &mut found);
    if case.supports_vision.is_some() && replayed.vision != case.supports_vision {
        found.push(format!("supports_vision is {:?}", replayed.vision));
    }
    let expected = &case.expected;
    let list = |items: &Option<Vec<Value>>| items.clone().map(Value::Array);
    let texts = expected.text.clone().map(Value::from);
    match &replayed.outcome {
        Some(Outcome::Response(Ok(response))) => {
            let expected = expected.response.as_ref();
            result_differs(
                case,
                "the response",
                expected,
                &response.written(),
                &mut found,
            );
            end_differs(case, None, &mut found);
        }
        Some(Outcome::Models(Ok(models))) => {
            let expected = list(&expected.models);
            result_differs(case, "the models", expected.as_ref(), models, &mut found);
            end_differs(case, None, &mut found);
        }
        Some(Outcome::Response(Err(error)) | Outcome::Models(Err(error))) => {
            end_differs(case, Some(error), &mut found);
        }
        // What a stream gave before it failed is compared too.
        Some(Outcome::Events(events, error)) => {
            let expected = list(&expected.events);
            let events: Vec<Value> = events.iter().map(Form::written).collect();
            result_differs(case, "the events", expected.as_ref(), &events, &mut found);
            end_differs(case, error.as_ref(), &mut found);
        }
        Some(Outcome::Text(text, error)) => {
            result_differs(case, "the text", texts.as_ref(), text, &mut found);
            end_differs(case, error.as_ref(), &mut found);
        }
        Some(Outcome::Images(given, told)) => {
            super::images::differs(case, given, told, &mut found);
        }
        Some(Outcome::Delivery(given, measures)) => {
            super::delivery::differs(case, given, measures, &mut found);
        }
        None => found.push("nothing was asked".to_owned()),
    }
    found
}
