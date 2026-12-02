//! The replay of what an SMS provider's signature check decides of a
//! webhook, and what its webhook readers make of a payload, against the
//! cases captured on `RoomKit`'s Python provider
//! (`python_<vendor>_sms_signature_cases.json`,
//! `python_<vendor>_sms_inbound_cases.json`).
//!
//! A case holds a call's input and what Python gave of it, an answer or the
//! error it raised, in the form its fixture writes. The provider's crate
//! writes what it gives in the same form ([`decided`], [`parsed`],
//! [`read`]), and the replay compares the two member by member, whatever
//! the order of an object's members: where Python raised, the provider must
//! fail, in its own words, for no port reproduces Python's classes and the
//! fixture compares no word of them; elsewhere it must give the same value.
//!
//! No case is left out silently. A case the provider gives otherwise than
//! Python is named ([`Named`]), with the reason and the start of each
//! difference its replay shows: it must differ in those and in nothing
//! else, and a named case that replays as Python fails the test. So is a
//! case whose call the provider's crate does not have yet.

use std::collections::BTreeMap;
use std::fmt::Display;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use roomkit::providers::sms::WebhookMeta;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, Timestamp};
use serde::Deserialize;
use serde_json::{Value, json};

/// A fixture of an SMS provider's webhook cases: its signature checks, or
/// what its readers make of a payload.
#[derive(Debug, Deserialize)]
pub struct Checks {
    /// The cases, in the order the fixture writes them.
    pub cases: Vec<Check>,
}

impl Checks {
    /// The fixture `text` writes.
    #[must_use]
    pub fn read(text: &str) -> Self {
        serde_json::from_str(text).unwrap()
    }

    /// The case named `name`.
    #[must_use]
    pub fn case(&self, name: &str) -> &Check {
        let found = self.cases.iter().find(|case| case.name == name);
        found.unwrap_or_else(|| panic!("no case {name}"))
    }
}

/// One webhook case: the call, the provider's configuration where the call
/// needs a provider, its input and what Python gave. The members the
/// replay does not read (`kinds`, `note`, `compare`, which says that no
/// word of an error is compared) are left out.
#[derive(Debug, Deserialize)]
pub struct Check {
    /// The case's name, one of a kind in its fixture.
    pub name: String,
    /// The call the case makes: `verify_signature`, `inbound` (the vendor's
    /// parser and its reader of `WebhookMeta`), `extract_sms_meta`,
    /// `parse_inbound_steps` (webhooks parsed one after the other by one
    /// provider, which joins those it keeps for later).
    pub call: String,
    questioned: Option<String>,
    /// The configuration of the provider, as its fixture writes it.
    pub config: Value,
    request: Value,
    expected: Value,
}

impl Check {
    /// What a signature case passes the check.
    #[must_use]
    pub fn signed(&self) -> Signed {
        serde_json::from_value(self.request.clone()).unwrap()
    }

    /// What the case hands its call, as its fixture writes it: for a case
    /// whose request no form of this module reads.
    #[must_use]
    pub const fn request(&self) -> &Value {
        &self.request
    }

    /// What an inbound case hands a reader.
    #[must_use]
    pub fn received(&self) -> Received {
        serde_json::from_value(self.request.clone()).unwrap()
    }

    /// What a case of `parse_inbound_steps` runs.
    #[must_use]
    pub fn stepped(&self) -> Stepped {
        serde_json::from_value(self.request.clone()).unwrap()
    }
}

/// What a case of `parse_inbound_steps` runs through one provider: what
/// `configure_mms` is called with, then its steps, in order, nothing
/// running between two.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stepped {
    /// What `configure_mms` is called with; `None` for no call.
    pub configure_mms: Option<MmsConfigured>,
    /// The steps, in order.
    pub steps: Vec<Step>,
}

/// What a case calls `configure_mms` with.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MmsConfigured {
    /// How long a first part waits for the rest, in seconds.
    pub timeout_seconds: f64,
    /// The callback a first part whose rest did not come is handed to;
    /// `None` for none.
    pub on_timeout: Option<OnTimeout>,
}

/// The kind of callback a case hands `configure_mms`, each keeping the
/// messages it is handed.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OnTimeout {
    /// A coroutine function: it keeps a message once awaited.
    Async,
    /// A function: it keeps a message before it returns.
    Sync,
}

/// One step of a case of `parse_inbound_steps`.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Step {
    /// A webhook parsed: it gives a message, or nothing, kept for later.
    Parse(ParseStep),
    /// A wait of twice the timeout, so that every timer the steps before it
    /// started runs out first: it gives the messages the callback was
    /// handed meanwhile.
    Wait(WaitStep),
}

/// A webhook a step parses.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParseStep {
    /// The webhook's body as the application decoded it.
    pub parse: Metadata,
    /// The channel the message is said to come from.
    pub channel_id: ChannelId,
    /// Whether the webhook is parsed with the runtime running; `false` for
    /// a step run before it runs, where no timer can start.
    #[serde(default = "running")]
    pub running_loop: bool,
}

/// A step that waits past the timeout.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitStep {
    /// The wait, as the fixture says it: `past the timeout`.
    pub wait: String,
}

/// A step parses with the runtime running unless it says otherwise.
fn running() -> bool {
    true
}

/// What a signature check is passed, as a signature case writes it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    payload: Payload,
    /// The signature header's value, `None` for none.
    pub signature: Option<String>,
    /// The timestamp header's value, `None` for none.
    pub timestamp: Option<String>,
    /// The URL the vendor called, for a check that is told it; `None` for
    /// none.
    #[serde(default)]
    pub url: Option<String>,
    /// How old a signed timestamp may be, in seconds, for a check that is
    /// told.
    #[serde(default)]
    pub tolerance_seconds: Option<f64>,
}

/// A webhook's body as a fixture writes it: its text where it is UTF-8,
/// else its bytes in base64.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "lowercase")]
enum Payload {
    Text(String),
    Base64(String),
}

impl Signed {
    /// The webhook's body, as it arrived.
    #[must_use]
    pub fn payload(&self) -> Vec<u8> {
        match &self.payload {
            Payload::Text(text) => text.clone().into_bytes(),
            Payload::Base64(encoded) => STANDARD.decode(encoded).unwrap(),
        }
    }
}

/// What an inbound case hands a webhook reader.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Received {
    /// The webhook's body as the application decoded it.
    pub payload: Metadata,
    /// The channel the message is said to come from.
    pub channel_id: ChannelId,
    /// The vendor's name a case of `extract_sms_meta` reads the payload as.
    #[serde(default)]
    pub provider: Option<String>,
}

/// A failure, as the replay writes the provider's: its words, under a
/// member no Python form has.
fn failed(said: impl Display) -> Value {
    json!({"error": {"rust": said.to_string()}})
}

/// What a signature check decided, in the fixture's form: `{"result":
/// bool}`, or its failure.
pub fn decided<E: Display>(given: Result<bool, E>) -> Value {
    match given {
        Ok(decided) => json!({ "result": decided }),
        Err(error) => failed(error),
    }
}

/// What a parser gave of a payload, in the fixture's form: `{"message":
/// ...}`, the message as Python's `model_dump(mode="json")` writes it;
/// `{"buffered": true}` for a payload the parser keeps for later (`None`);
/// or its failure.
pub fn parsed<E: Display>(given: Result<Option<InboundMessage>, E>) -> Value {
    match given {
        Ok(Some(message)) => json!({ "message": message_form(&message) }),
        Ok(None) => json!({ "buffered": true }),
        Err(error) => failed(error),
    }
}

/// What a parser that gives a list of messages gave of a payload, in the
/// fixture's form: `{"messages": [...]}`, each message as Python's
/// `model_dump(mode="json")` writes it; or its failure.
pub fn parsed_all<E: Display>(given: Result<Vec<InboundMessage>, E>) -> Value {
    match given {
        Ok(messages) => {
            json!({ "messages": messages.iter().map(message_form).collect::<Vec<_>>() })
        }
        Err(error) => failed(error),
    }
}

/// What a reader of `WebhookMeta` gave, in the fixture's form: its fields,
/// its two properties, and what it converts to, the message it received on
/// `channel_id` and its delivery status; or its failure.
pub fn read<E: Display>(given: Result<WebhookMeta, E>, channel_id: &ChannelId) -> Value {
    let meta = match given {
        Ok(meta) => meta,
        Err(error) => return failed(error),
    };
    let status = serde_json::to_value(meta.to_status()).unwrap();
    json!({
        "fields": fields_of(&meta),
        "is_inbound": meta.is_inbound(),
        "is_status": meta.is_status(),
        "to_inbound": parsed(meta.to_inbound(channel_id).map(Some)),
        "to_status": { "status": status },
    })
}

/// What a wait step gave, in the fixture's form: `{"handed": [...]}`, the
/// messages the callback was handed meanwhile, in order.
#[must_use]
pub fn handed(messages: &[InboundMessage]) -> Value {
    let messages: Vec<Value> = messages.iter().map(message_form).collect();
    json!({ "handed": messages })
}

/// What the steps of a case gave, in the fixture's form: `{"steps":
/// [...]}`, each as [`parsed`] or [`handed`] writes it.
#[must_use]
pub fn steps(given: Vec<Value>) -> Value {
    Value::Object(serde_json::Map::from_iter([(
        "steps".to_owned(),
        Value::Array(given),
    )]))
}

/// A message as Python's `InboundMessage.model_dump(mode="json")` writes
/// it. Python's model has a member Rust's has not, `session`, the voice
/// session a message belongs to, which no webhook carries: it is written
/// `null`.
pub(crate) fn message_form(message: &InboundMessage) -> Value {
    let mut form = serde_json::to_value(message).unwrap();
    let members = form.as_object_mut().unwrap();
    members.entry("session").or_insert(Value::Null);
    form
}

/// The fields of `meta`, as the fixture writes them: its timestamp in ISO
/// 8601, as Python's `isoformat` writes it.
fn fields_of(meta: &WebhookMeta) -> Value {
    json!({
        "provider": meta.provider,
        "sender": meta.sender,
        "recipient": meta.recipient,
        "body": meta.body,
        "external_id": meta.external_id,
        "timestamp": meta.timestamp.map(Timestamp::to_iso_offset),
        "raw": meta.raw,
        "media_urls": meta.media_urls,
        "direction": meta.direction,
        "event_type": meta.event_type,
    })
}

/// What a value of a call's form says: an answer, or a failure, Python's
/// or the provider's.
enum Form<'a> {
    /// Python's error, `{"error": {"class": ...}}`.
    PythonFailed(&'a Value),
    /// The provider's failure, `{"error": {"rust": words}}`: its words.
    Failed(&'a Value),
    /// Anything else.
    Answer,
}

/// What `value` says, a failure or an answer.
fn form_of(value: &Value) -> Form<'_> {
    let only = value.as_object().filter(|members| members.len() == 1);
    let error = only.and_then(|members| members.get("error"));
    match error {
        Some(error) if error.get("class").is_some() => Form::PythonFailed(error),
        Some(error) if error.get("rust").is_some() => Form::Failed(&error["rust"]),
        _ => Form::Answer,
    }
}

/// `name` under `at`, a path of members.
fn under(at: &str, name: &str) -> String {
    if at.is_empty() {
        name.to_owned()
    } else {
        format!("{at}.{name}")
    }
}

/// Every way `gave`, what the provider gave, differs from `expected`, what
/// Python gave, at the path `at`.
fn differ(at: &str, expected: &Value, gave: &Value, found: &mut Vec<String>) {
    match (form_of(expected), form_of(gave)) {
        (Form::PythonFailed(_), Form::Failed(_)) => return,
        (Form::PythonFailed(error), Form::Answer | Form::PythonFailed(_)) => {
            let class = error["class"].as_str().unwrap_or_default();
            return found.push(format!(
                "{at}: an answer where Python fails ({class}): {gave}"
            ));
        }
        (Form::Answer | Form::Failed(_), Form::Failed(said)) => {
            let said = said.as_str().unwrap_or_default();
            return found.push(format!("{at}: a failure where Python answers: {said}"));
        }
        (Form::Answer | Form::Failed(_), Form::Answer | Form::PythonFailed(_)) => {}
    }
    let (Value::Object(expected), Value::Object(gave)) = (expected, gave) else {
        if expected != gave {
            found.push(format!("{at} is {gave}, where Python gives {expected}"));
        }
        return;
    };
    for (name, member) in expected {
        let at = under(at, name);
        match gave.get(name) {
            Some(given) => differ(&at, member, given, found),
            None => found.push(format!("{at}: nothing where Python gives {member}")),
        }
    }
    for (name, member) in gave
        .iter()
        .filter(|(name, _)| !expected.contains_key(*name))
    {
        found.push(format!(
            "{}: {member} where Python gives none",
            under(at, name)
        ));
    }
}

/// Every way `given` differs from what Python gave of `case`: none when the
/// provider gives what Python gave. `None` stands for a call the
/// provider's crate does not have.
fn differences(case: &Check, given: Option<&Value>) -> Vec<String> {
    let Some(given) = given else {
        return vec![format!("the call {} is not ported", case.call)];
    };
    let mut found = Vec::new();
    differ("", &case.expected, given, &mut found);
    found
}

/// A named case: its name in the fixture, why the provider gives it
/// otherwise than Python, and the start of each difference its replay
/// shows, in order.
pub type Entry = (&'static str, &'static str, &'static [&'static str]);

/// The webhook cases a provider gives otherwise than Python, each in the
/// list its case belongs to.
#[derive(Clone, Copy, Debug)]
pub struct Named {
    /// The cases the fixture questions: a behaviour of Python that is not
    /// settled, which the provider is decided otherwise.
    pub questioned_otherwise: &'static [Entry],
    /// The cases the provider gives otherwise by a rule of its own, where
    /// the fixture questions nothing.
    pub by_its_own_rule: &'static [Entry],
    /// The cases of a call the provider's crate does not have yet.
    pub not_ported: &'static [Entry],
}

impl Named {
    /// The named cases, by name: the differences each entry states.
    fn stated(&self) -> BTreeMap<&'static str, &'static [&'static str]> {
        let lists = [
            self.questioned_otherwise,
            self.by_its_own_rule,
            self.not_ported,
        ];
        let entries = lists.into_iter().flatten();
        entries
            .map(|(name, _, differs)| (*name, *differs))
            .collect()
    }

    /// Fails unless each named case is a case of `checks`, in the list its
    /// case belongs to, says why, and states a difference; and unless no
    /// case is named twice.
    pub fn set_apart(&self, checks: &Checks) {
        let lists = [
            (self.questioned_otherwise, Some(true)),
            (self.by_its_own_rule, Some(false)),
            (self.not_ported, None),
        ];
        for (entries, questioned) in lists {
            for (name, reason, differs) in entries {
                let case = checks.case(name);
                if let Some(questioned) = questioned {
                    assert_eq!(case.questioned.is_some(), questioned, "{name}");
                }
                assert!(reason.ends_with('.') && !differs.is_empty(), "{name}");
            }
        }
        let listed =
            self.questioned_otherwise.len() + self.by_its_own_rule.len() + self.not_ported.len();
        assert_eq!(self.stated().len(), listed, "a case is named twice");
    }
}

/// How a replayed case stands: `Ok(true)` as Python, `Ok(false)` as its
/// entry among the named cases states, else what is wrong.
fn judged(found: &[String], stated: Option<&[&str]>) -> Result<bool, String> {
    match stated {
        None if found.is_empty() => Ok(true),
        None => Err(found.join("; ")),
        Some(_) if found.is_empty() => Err("named, and it replays as Python".to_owned()),
        Some(stated) => {
            let as_stated = found.len() == stated.len()
                && found
                    .iter()
                    .zip(stated)
                    .all(|(found, stated)| found.starts_with(stated));
            if as_stated {
                Ok(false)
            } else {
                Err(format!("{OTHERWISE}, {stated:?}: {found:?}"))
            }
        }
    }
}

/// What a replay says of a named case that differs from Python otherwise
/// than its entry states.
pub const OTHERWISE: &str = "it differs from Python otherwise than its entry states";

/// Replays every case of `checks`, `given` writing what the provider gives
/// of each (`None` for a call its crate does not have): how many replayed
/// as Python, and how many are among `named` and differ as their entry
/// states. Fails for a case that is neither, and for a named case that
/// replays as Python.
pub fn replayed_or_named(
    checks: &Checks,
    named: &Named,
    given: impl Fn(&Check) -> Option<Value>,
) -> (usize, usize) {
    let stated = named.stated();
    let (mut as_python, mut otherwise, mut failures) = (0, 0, Vec::new());
    for case in &checks.cases {
        let found = differences(case, given(case).as_ref());
        match judged(&found, stated.get(case.name.as_str()).copied()) {
            Ok(true) => as_python += 1,
            Ok(false) => otherwise += 1,
            Err(wrong) => failures.push(format!("{}: {wrong}", case.name)),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    (as_python, otherwise)
}

/// One thing made wrong in what a case gave: its name, a word of the
/// difference the replay must find, and what makes it wrong.
pub type Wrong = (&'static str, &'static str, fn(&mut Value));

/// Replays the case `name` of `checks`, requires that it is as Python, then
/// requires the replay to refuse each of `wrongs`, with its word in what is
/// said: the self-test of what a webhook replay compares.
pub fn refuses(
    checks: &Checks,
    name: &str,
    given: impl Fn(&Check) -> Option<Value>,
    wrongs: &[Wrong],
) {
    let case = checks.case(name);
    for (what, word, wrong) in wrongs {
        let mut gave = given(case).unwrap();
        assert_eq!(
            differences(case, Some(&gave)),
            Vec::<String>::new(),
            "{name}"
        );
        wrong(&mut gave);
        let found = differences(case, Some(&gave));
        let said = found.iter().any(|difference| difference.contains(word));
        assert!(said, "{name}, {what}: {found:?}");
    }
}

/// Replays the case `name` of `checks`, one of `named`, requires that it
/// differs as its entry states, then that the replay refuses it once it
/// gives what Python gave, and once it differs in one thing more.
pub fn held_to_its_entry(
    checks: &Checks,
    named: &Named,
    name: &str,
    given: impl Fn(&Check) -> Option<Value>,
) {
    let case = checks.case(name);
    let stated = named.stated().get(name).copied();
    assert!(stated.is_some(), "{name} is not named");
    let gave = given(case).unwrap();
    assert_eq!(
        judged(&differences(case, Some(&gave)), stated),
        Ok(false),
        "{name}"
    );
    let as_python = as_given(&case.expected);
    let said = judged(&differences(case, Some(&as_python)), stated).unwrap_err();
    assert!(said.contains("replays as Python"), "{name}: {said}");
    let mut more = gave;
    more.as_object_mut()
        .unwrap()
        .insert("more".to_owned(), Value::Null);
    let said = judged(&differences(case, Some(&more)), stated).unwrap_err();
    assert!(said.contains(OTHERWISE), "{name}: {said}");
}

/// What Python gave, `expected`, as a provider that gives the same would
/// write it: each of Python's errors as a failure of the provider's.
fn as_given(expected: &Value) -> Value {
    match (form_of(expected), expected) {
        (Form::PythonFailed(error), _) => failed(error["text"].as_str().unwrap_or_default()),
        (_, Value::Object(members)) => {
            let members = members
                .iter()
                .map(|(name, member)| (name.clone(), as_given(member)));
            Value::Object(members.collect())
        }
        _ => expected.clone(),
    }
}

/// For a signature case Python answers: the other answer, and a failure.
pub const SIGNATURE: [Wrong; 2] = [
    ("the other answer", "result is", |v| {
        let decided = v["result"].as_bool().unwrap();
        v["result"] = Value::from(!decided);
    }),
    ("a failure", "a failure where Python answers", |v| {
        *v = failed("no");
    }),
];

/// For a case whose call Python failed: an answer.
pub const FAILURE: [Wrong; 1] = [("an answer", "an answer where Python fails", |v| {
    *v = json!({ "result": false });
})];

/// For an inbound case Python's parser answers with a message: another
/// sender, another content, a member more, a member less, a failure.
pub const MESSAGE: [Wrong; 5] = [
    ("another sender", "parse.message.sender_id is", |v| {
        v["parse"]["message"]["sender_id"] = Value::from("+15550000000");
    }),
    ("another content", "parse.message.content", |v| {
        v["parse"]["message"]["content"] =
            json!({"type": "text", "body": "other", "language": null});
    }),
    ("a member more", "where Python gives none", |v| {
        v["parse"]["message"]["metadata"]["other"] = Value::from(1);
    }),
    ("a member less", "parse.message.raw_payload: nothing", |v| {
        v["parse"]["message"]
            .as_object_mut()
            .unwrap()
            .remove("raw_payload");
    }),
    ("a failure", "parse: a failure where Python answers", |v| {
        v["parse"] = failed("no");
    }),
];

/// For an inbound case Python's reader answers with a meta: another field,
/// another property, another conversion, a failure.
pub const META: [Wrong; 4] = [
    ("another body", "meta.fields.body is", |v| {
        v["meta"]["fields"]["body"] = Value::from("other");
    }),
    ("a status", "meta.is_status is", |v| {
        v["meta"]["is_status"] = Value::from(true);
    }),
    (
        "a conversion that fails",
        "meta.to_inbound: a failure",
        |v| {
            v["meta"]["to_inbound"] = failed("no");
        },
    ),
    ("a failure", "meta: a failure where Python answers", |v| {
        v["meta"] = failed("no");
    }),
];

/// For a case of `parse_inbound_steps`: a step less, and a step that gives
/// otherwise.
pub const STEPS: [Wrong; 2] = [
    ("a step less", "steps is", |v| {
        v["steps"].as_array_mut().unwrap().pop();
    }),
    ("a step otherwise", "steps is", |v| {
        v["steps"][0] = json!({ "handed": [] });
    }),
];

/// For an inbound case whose parse and read Python failed: an answer of
/// each.
pub const READ_FAILURE: [Wrong; 2] = [
    ("a message", "parse: an answer where Python fails", |v| {
        v["parse"] = json!({ "buffered": true });
    }),
    ("a meta", "meta: an answer where Python fails", |v| {
        v["meta"] = json!({ "fields": {} });
    }),
];
