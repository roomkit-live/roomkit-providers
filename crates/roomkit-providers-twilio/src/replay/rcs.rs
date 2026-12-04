//! The Twilio RCS provider held to the cases captured on RoomKit's Python
//! `TwilioRCSProvider` (`tests/fixtures/python_twilio_rcs_cases.json`,
//! `python_twilio_rcs_signature_cases.json` and
//! `python_twilio_rcs_inbound_cases.json`, written by
//! `scripts/generate_twilio_rcs_cases.py`): the same request sent, the same
//! result given, the same decision of a signature, the same message read of
//! a webhook.

use std::net::SocketAddr;

use roomkit::providers::rcs::{RcsProvider, SendOptions};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::RoomEvent;
use roomkit_providers_client::Client;
use roomkit_providers_client::harness::named::{Does, Entry, Instead, Named, Says, fails};
use roomkit_providers_client::harness::rcs::{
    CHANNEL, Checked, Delivers, MEASURES, RESULT, Sent, UNBUILT, refuses, replayed_or_named,
};
use roomkit_providers_client::harness::self_test::REQUEST;
use roomkit_providers_client::harness::sms::BASIC;
use roomkit_providers_client::harness::sms::webhook::{
    self, Check, Checks, MESSAGE, READ_FAILURE, SIGNATURE, decided, parsed,
};
use roomkit_providers_client::harness::{Fixture, Replays};
use serde_json::{Value, json};

use crate::{TwilioRcs, TwilioRcsConfig, TwilioVerifyOptions, parse_twilio_rcs_webhook};

const FIXTURE: &str = include_str!("../../tests/fixtures/python_twilio_rcs_cases.json");
const SIGNATURES: &str =
    include_str!("../../tests/fixtures/python_twilio_rcs_signature_cases.json");
const INBOUND: &str = include_str!("../../tests/fixtures/python_twilio_rcs_inbound_cases.json");

impl Replays for TwilioRcs {
    const KEY_HEADER: &'static str = "authorization";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let config: TwilioRcsConfig =
            serde_json::from_value(config.clone()).map_err(|refused| {
                ProviderError::new(refused.to_string(), ProviderErrorOptions::default())
            })?;
        Self::new(config)
    }

    fn client(&mut self) -> &mut Client {
        &mut self.client
    }

    fn point_at(&mut self, fake: SocketAddr) {
        Self::point_at(self, fake);
    }
}

/// The provider's error, as the replay compares it.
fn provider_error(error: roomkit::ChannelError) -> ProviderError {
    match error.downcast::<ProviderError>() {
        Ok(error) => *error,
        Err(other) => ProviderError::new(other.to_string(), ProviderErrorOptions::default()),
    }
}

impl Delivers for TwilioRcs {
    const KEY: &'static str = "auth_token";

    fn delivered<'a>(&'a self, event: &'a RoomEvent, to: &'a str, fallback: bool) -> Sent<'a> {
        let options = SendOptions { fallback };
        Box::pin(async move {
            let sent = RcsProvider::send(self, event, to, options).await;
            sent.map_err(provider_error)
        })
    }

    fn checked<'a>(&'a self, phone_number: &'a str) -> Checked<'a> {
        Box::pin(async move {
            let checked = RcsProvider::check_capability(self, phone_number).await;
            checked.map_err(provider_error)
        })
    }
}

/// Why a request that got no answer says the client's words.
const TRANSPORT_WORDS: &str = "Python's result repeats what httpx says of a connection that \
     failed (\"All connection attempts failed\", \"peer closed connection without sending \
     complete message body\"). The shared client says the same of both, in its own words, \
     which name no URL.";

/// What the provider does of a request that got no answer: one request,
/// a failed result in the client's words.
const LOST: Instead = Instead {
    requests: 1,
    does: Does::Delivers(false, Some("the connection to the provider failed")),
};

/// A named case of a request that got no answer.
const fn lost(name: &'static str) -> Entry {
    (name, TRANSPORT_WORDS, &["the result"], LOST)
}

/// Why an answer of success Python cannot read is no error of Python's
/// class.
const PYTHON_READER: &str = "Python lets its own reader's error out of send: json's \
     JSONDecodeError, an AttributeError of an answer that is no dict, pydantic's \
     ValidationError of a sid that is no text. The provider fails with its own words, which \
     say what it could not read.";

/// A named case of an answer of success the provider cannot read, and what
/// it says of it.
const fn unread(name: &'static str, says: &'static str) -> Entry {
    (name, PYTHON_READER, &["a "], fails(None, false, says))
}

/// A named case of an answer of success that is no JSON.
const fn no_json(name: &'static str) -> Entry {
    let says = Says::Holding("Twilio's answer is no JSON: ");
    let does = Does::Fails(None, false, None, says);
    (name, PYTHON_READER, &["a "], Instead { requests: 1, does })
}

/// Why a refusal that repeats the auth token is handed on without it.
const KEY_REPEATED: &str = "Python's result copies the refusal's message into its data as \
     Twilio wrote it, the auth token included (questioned on RMK-2284). The provider hands \
     it on with the mark in the token's place, as every failure of this repository leaves \
     without a secret (RMK-1868).";

/// The send cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[(
        "a_refusal_that_repeats_the_key",
        KEY_REPEATED,
        &["the result"],
        Instead {
            requests: 1,
            does: Does::Delivers(false, Some("twilio_20003")),
        },
    )],
    only_python: &[
        unread("a_sid_that_is_no_text", "Twilio's sid is no text"),
        unread(
            "an_answer_that_is_a_list",
            "Twilio's answer is no JSON object",
        ),
        no_json("an_answer_that_is_no_json"),
        no_json("an_empty_answer"),
    ],
    by_its_own_rule: &[lost("refused"), lost("lost_midway")],
};

#[tokio::test]
async fn every_send_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    NAMED.set_apart(&fixture);
    let (as_python, named) = replayed_or_named::<TwilioRcs>(&fixture, &NAMED).await;
    assert_eq!((as_python, named), (70, 7));
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_python_did_not_do() {
    let fixture = Fixture::read(FIXTURE);
    refuses::<TwilioRcs>(&fixture, "a_text_message", &RESULT).await;
    refuses::<TwilioRcs>(&fixture, "a_text_message", &CHANNEL).await;
    refuses::<TwilioRcs>(&fixture, "a_text_message", &MEASURES).await;
    refuses::<TwilioRcs>(&fixture, "a_message_with_no_fallback", &REQUEST).await;
    refuses::<TwilioRcs>(&fixture, "a_text_message", &BASIC).await;
    refuses::<TwilioRcs>(&fixture, "a_host_over_http_elsewhere", &UNBUILT).await;
    let unserviced = "a_configuration_without_a_messaging_service";
    refuses::<TwilioRcs>(&fixture, unserviced, &UNBUILT).await;
}

/// What the provider's `verify_signature` decides of a signature case's
/// request, told the URL the case names.
fn verified(case: &Check) -> Option<Value> {
    let config: TwilioRcsConfig = serde_json::from_value(case.config.clone()).unwrap();
    let provider = TwilioRcs::new(config).unwrap();
    let signed = case.signed();
    let options = TwilioVerifyOptions {
        timestamp: signed.timestamp.clone(),
        url: signed.url.clone(),
    };
    let signature = signed.signature.as_deref().unwrap_or_default();
    let decision = provider.verify_signature(&signed.payload(), signature, options);
    case.call.eq("verify_signature").then(|| decided(decision))
}

/// What the parser makes of an inbound case's payload.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the webhook replay takes none for a call not ported: every call here is"
)]
fn received(case: &Check) -> Option<Value> {
    let received = case.received();
    let read = parse_twilio_rcs_webhook(&received.payload, &received.channel_id);
    Some(json!({ "parse": parsed(read.map(Some)) }))
}

/// Why a JSON body must be the one its URL's hash names.
const BODY_HASH: &str = "Python's check reads no bodySHA256, so any JSON body verifies with \
     the signature of its URL. The provider checks that the body is the one the URL's \
     bodySHA256 names, as Twilio signs a JSON body (HITL 8ab11c41, RMK-2284); these cases' \
     hash names no body.";

/// The signature cases decided otherwise than Python: the SMS provider's.
const SIGNATURES_NAMED: webhook::Named = webhook::Named {
    questioned_otherwise: &[(
        "another_json_body_and_the_same_signature",
        BODY_HASH,
        &["result is false"],
    )],
    by_its_own_rule: &[(
        "a_json_body_and_the_signature_of_its_url",
        BODY_HASH,
        &["result is false"],
    )],
    not_ported: &[],
};

/// The webhook cases read otherwise than Python: none.
const INBOUND_NAMED: webhook::Named = webhook::Named {
    questioned_otherwise: &[],
    by_its_own_rule: &[],
    not_ported: &[],
};

#[test]
fn every_signature_is_decided_as_python() {
    let checks = Checks::read(SIGNATURES);
    SIGNATURES_NAMED.set_apart(&checks);
    let (as_python, named) = webhook::replayed_or_named(&checks, &SIGNATURES_NAMED, verified);
    assert_eq!((as_python, named), (29, 2));
}

#[test]
fn every_webhook_is_read_as_python() {
    let checks = Checks::read(INBOUND);
    INBOUND_NAMED.set_apart(&checks);
    let (as_python, named) = webhook::replayed_or_named(&checks, &INBOUND_NAMED, received);
    assert_eq!((as_python, named), (33, 0));
}

// The replay compares what it says it compares: each wrong refused.
#[test]
fn the_webhook_replay_refuses_what_python_did_not_do() {
    let signatures = Checks::read(SIGNATURES);
    webhook::refuses(&signatures, "a_valid_signature", verified, &SIGNATURE);
    let inbound = Checks::read(INBOUND);
    webhook::refuses(&inbound, "an_rcs_message", received, &MESSAGE);
    let malformed = "a_count_that_is_no_number";
    webhook::refuses(&inbound, malformed, received, &READ_FAILURE[..1]);
}
