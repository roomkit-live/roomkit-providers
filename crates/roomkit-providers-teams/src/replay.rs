//! The replay of the cases captured on `RoomKit`'s Python Teams provider:
//! what its readers make of an activity
//! (`python_teams_inbound_cases.json`, written by
//! `scripts/generate_teams_cases.py`).

use roomkit_core::model::ChannelId;
use roomkit_providers_client::harness::sms::webhook::{self, Check, Checks, Wrong, parsed_all};
use serde_json::{Value, json};

use crate::{is_bot_added, parse_teams_activity, parse_teams_reactions, parse_teams_webhook};

const INBOUND: &str = include_str!("../tests/fixtures/python_teams_inbound_cases.json");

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
