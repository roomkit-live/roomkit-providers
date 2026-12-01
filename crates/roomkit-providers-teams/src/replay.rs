//! The replay of the cases captured on `RoomKit`'s Python Teams provider:
//! what its readers make of an activity
//! (`python_teams_inbound_cases.json`, written by
//! `scripts/generate_teams_cases.py`).

use roomkit_core::model::ChannelId;
use roomkit_providers_client::harness::sms::webhook::{self, Check, Checks, Wrong, parsed_all};
use serde_json::{Value, json};

use crate::auth::{Instant, Keys, verify_authorization};
use crate::{is_bot_added, parse_teams_activity, parse_teams_reactions, parse_teams_webhook};

const INBOUND: &str = include_str!("../tests/fixtures/python_teams_inbound_cases.json");
const CONFIGS: &str = include_str!("../tests/fixtures/python_teams_config_cases.json");
const SIGNATURES: &str = include_str!("../tests/fixtures/python_teams_signature_cases.json");

/// A failure, as the replay writes the port's.
fn failed(said: impl std::fmt::Display) -> Value {
    json!({"error": {"rust": said.to_string()}})
}

/// What the port's reader the case names gives for its activity, in the
/// fixture's form. An activity that is no object reaches no reader: the
/// port takes an object, and the binding refuses any other value, as
/// Python's reader fails on it.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the webhook replay takes none for a call not ported: every reader here is"
)]
fn received(case: &Check) -> Option<Value> {
    let request = case.request();
    let Some(payload) = request["payload"].as_object() else {
        return Some(failed("an activity that is no object"));
    };
    let given = match request["reader"].as_str().unwrap_or_default() {
        "parse_teams_webhook" => {
            let channel: ChannelId = serde_json::from_value(request["channel_id"].clone()).unwrap();
            parsed_all(parse_teams_webhook(payload, &channel))
        }
        "parse_teams_activity" => match parse_teams_activity(payload) {
            Ok(fields) => json!({ "fields": fields }),
            Err(error) => failed(error),
        },
        "is_bot_added" => match is_bot_added(payload, request["bot_id"].as_str()) {
            Ok(added) => json!({ "added": added }),
            Err(error) => failed(error),
        },
        "parse_teams_reactions" => match parse_teams_reactions(payload) {
            Ok(reactions) => json!({ "reactions": reactions }),
            Err(error) => failed(error),
        },
        other => panic!("no reader {other}"),
    };
    Some(given)
}

/// The inbound cases read otherwise than Python: none.
const INBOUND_NAMED: webhook::Named = webhook::Named {
    questioned_otherwise: &[],
    by_its_own_rule: &[],
    not_ported: &[],
};

#[test]
fn every_activity_is_read_as_python() {
    let checks = Checks::read(INBOUND);
    INBOUND_NAMED.set_apart(&checks);
    let (as_python, named) = webhook::replayed_or_named(&checks, &INBOUND_NAMED, received);
    assert_eq!((as_python, named), (83, 0));
}

/// A reader's answer where Python's fails.
const ANSWERED: [Wrong; 1] = [("an answer", "an answer where Python fails", |given| {
    *given = json!({"messages": []});
})];

/// A message made otherwise than Python's: its text, its mention.
const MESSAGE: [Wrong; 2] = [
    ("another text", "messages", |given| {
        given["messages"][0]["content"]["body"] = json!("another text");
    }),
    ("no mention", "messages", |given| {
        given["messages"][0]["metadata"]["bot_mentioned"] = json!(false);
    }),
];

/// An activity's fields read otherwise than Python's: its group flag, a
/// field more.
const FIELDS: [Wrong; 2] = [
    ("a group flag as a boolean", "is_group", |given| {
        given["fields"]["is_group"] = json!(true);
    }),
    ("a field more", "where Python gives none", |given| {
        given["fields"]["locale"] = json!("fr-FR");
    }),
];

// The replay compares what it says it compares: each wrong refused.
#[test]
fn the_inbound_replay_refuses_what_python_did_not_do() {
    let inbound = Checks::read(INBOUND);
    webhook::refuses(&inbound, "webhook_text_a_number", received, &ANSWERED);
    webhook::refuses(
        &inbound,
        "webhook_a_group_message_mentioning_the_bot",
        received,
        &MESSAGE,
    );
    webhook::refuses(
        &inbound,
        "activity_is_group_a_truthy_text",
        received,
        &FIELDS,
    );
}

/// What the port's check decides of a signature case: its request's
/// header and body, Microsoft's documents the case serves, at its instant;
/// and the URLs it fetched, in order.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the webhook replay takes none for a call not ported: the check is"
)]
fn verified(case: &Check) -> Option<Value> {
    let request = case.request();
    let documents = request["documents"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let mut fetched = Vec::new();
    let mut fetch = |url: &str| {
        fetched.push(url.to_owned());
        documents
            .get(url)
            .cloned()
            .ok_or_else(|| format!("no document at {url}"))
    };
    let mut at = Instant {
        now: request["now"].as_f64().unwrap(),
        keys_now: 1000.0,
        fetch: &mut fetch,
    };
    let app_id = case.config["app_id"].as_str().unwrap();
    let signature = request["signature"].as_str().unwrap();
    let body = body_of(&request["payload"]);
    let decided = verify_authorization(signature, &body, app_id, &mut Keys::default(), &mut at);
    Some(json!({ "result": decided, "fetched": fetched }))
}

/// A body as the fixture writes it: its text where it is UTF-8, else its
/// bytes in base64.
fn body_of(written: &Value) -> Vec<u8> {
    if let Some(text) = written["text"].as_str() {
        return text.as_bytes().to_vec();
    }
    let encoded = written["base64"].as_str().unwrap();
    base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded).unwrap()
}

/// The signature cases decided otherwise than Python.
const SIGNATURES_NAMED: webhook::Named = webhook::Named {
    questioned_otherwise: &[],
    by_its_own_rule: &[(
        "a_1024_bit_key",
        "ring verifies RSA signatures with keys of 2048 bits and more; Python's cryptography \
         accepts a shorter one, with a warning. Microsoft's keys are of 2048 bits.",
        &["result is false, where Python gives true"],
    )],
    not_ported: &[],
};

#[test]
fn every_signature_is_decided_as_python() {
    let checks = Checks::read(SIGNATURES);
    SIGNATURES_NAMED.set_apart(&checks);
    let (as_python, named) = webhook::replayed_or_named(&checks, &SIGNATURES_NAMED, verified);
    assert_eq!((as_python, named), (64, 1));
}

/// What the port keeps of a configuration case, as its JSON form writes
/// it, or the words it refuses it in, Python's where its validator refuses.
#[test]
fn every_configuration_is_kept_or_refused_as_python() {
    let fixture: Value = serde_json::from_str(CONFIGS).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    let mut wrong = Vec::new();
    for case in cases {
        let name = &case["name"];
        let expected = &case["expected"];
        match serde_json::from_value::<crate::TeamsConfig>(case["config"].clone()) {
            Ok(config) => {
                let written = serde_json::to_value(&config).unwrap();
                if written != expected["written"] {
                    wrong.push(format!(
                        "{name}: {written}, where Python writes {}",
                        expected["written"]
                    ));
                }
            }
            Err(error) => {
                let said = expected["error"]["msg"].as_str();
                let Some(said) = said else {
                    wrong.push(format!("{name}: refused, where Python keeps it"));
                    continue;
                };
                let validator = said.strip_prefix("Value error, ");
                if validator.is_some_and(|said| said != error.to_string()) {
                    wrong.push(format!("{name}: {error}, where Python says {said}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(cases.len(), 16, "the fixture holds its cases");
}
