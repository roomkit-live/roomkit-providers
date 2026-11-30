//! The Telnyx RCS provider held to the cases captured on RoomKit's Python
//! `TelnyxRCSProvider` (`tests/fixtures/python_telnyx_rcs_cases.json`,
//! `python_telnyx_rcs_signature_cases.json` and
//! `python_telnyx_rcs_inbound_cases.json`, written by
//! `scripts/generate_telnyx_rcs_cases.py`): the same request sent, the same
//! result given, the same answer of a number's capability, the same
//! decision of a signature, the same message read of a webhook.

use std::net::SocketAddr;

use roomkit::providers::rcs::{RcsProvider, SendOptions};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::RoomEvent;
use roomkit_providers_client::Client;
use roomkit_providers_client::harness::named::{Does, Entry, Instead, Named, Says, fails};
use roomkit_providers_client::harness::rcs::{
    ASKED, CAPABLE, CHANNEL, Checked, Delivers, MEASURES, RESULT, Sent, UNBUILT, refuses,
    replayed_or_named,
};
use roomkit_providers_client::harness::self_test::REQUEST;
use roomkit_providers_client::harness::sms::webhook::{
    self, Check, Checks, FAILURE, MESSAGE, READ_FAILURE, SIGNATURE, decided, parsed,
};
use roomkit_providers_client::harness::{Fixture, Replays};
use serde_json::{Value, json};

use crate::{
    ParseTelnyxWebhookOptions, TelnyxRcs, TelnyxRcsConfig, TelnyxRcsOptions, TelnyxVerifyOptions,
    parse_telnyx_rcs_webhook,
};

const FIXTURE: &str = include_str!("../../tests/fixtures/python_telnyx_rcs_cases.json");
const SIGNATURES: &str =
    include_str!("../../tests/fixtures/python_telnyx_rcs_signature_cases.json");
const INBOUND: &str = include_str!("../../tests/fixtures/python_telnyx_rcs_inbound_cases.json");

/// The fixture's clock, in seconds since 1970: 2026-01-01T00:00:00Z.
const CLOCK: f64 = 1_767_225_600.0;

impl Replays for TelnyxRcs {
    const KEY_HEADER: &'static str = "authorization";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let config: TelnyxRcsConfig =
            serde_json::from_value(config.clone()).map_err(|refused| {
                ProviderError::new(refused.to_string(), ProviderErrorOptions::default())
            })?;
        Self::new(config, TelnyxRcsOptions::default())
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

impl Delivers for TelnyxRcs {
    const KEY: &'static str = "api_key";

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

/// A named case of a request that got no answer: one request, a failed
/// result in the client's words.
const fn lost(name: &'static str) -> Entry {
    let does = Does::Delivers(false, Some("the connection to the provider failed"));
    (
        name,
        TRANSPORT_WORDS,
        &["the result"],
        Instead { requests: 1, does },
    )
}

/// Why an answer of success Python cannot read is no error of Python's
/// class.
const PYTHON_READER: &str = "Python lets its own reader's error out of send and of \
     check_capability: json's JSONDecodeError, an AttributeError of an answer or a data that \
     is no dict, pydantic's ValidationError of an id that is no text. The provider fails with \
     its own words, which say what it could not read.";

/// A named case of an answer of success the provider cannot read, and what
/// it says of it.
const fn unread(name: &'static str, says: &'static str) -> Entry {
    (name, PYTHON_READER, &["a "], fails(None, false, says))
}

/// A named case of an answer of success that is no JSON.
const fn no_json(name: &'static str) -> Entry {
    let says = Says::Holding("Telnyx's answer is no JSON: ");
    let does = Does::Fails(None, false, None, says);
    (name, PYTHON_READER, &["a "], Instead { requests: 1, does })
}

/// Why a refusal that repeats the API key is handed on without it.
const KEY_REPEATED: &str = "Python's result copies the refusal's message into its data as \
     Telnyx wrote it, the API key included (questioned on RMK-2284). The provider hands \
     it on with the mark in the token's place, as every failure of this repository leaves \
     without a secret (RMK-1868).";

/// The send and capability cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[(
        "a_refusal_that_repeats_the_key",
        KEY_REPEATED,
        &["the result"],
        Instead {
            requests: 1,
            does: Does::Delivers(false, Some("telnyx_10009")),
        },
    )],
    only_python: &[
        unread("an_id_that_is_no_text", "Telnyx's id is no text"),
        unread("data_that_is_null", "Telnyx's data is no JSON object"),
        unread("data_that_is_a_list", "Telnyx's data is no JSON object"),
        unread(
            "an_answer_that_is_a_list",
            "Telnyx's answer is no JSON object",
        ),
        no_json("an_answer_that_is_no_json"),
        unread(
            "capabilities_that_are_null",
            "Telnyx's data is no JSON object",
        ),
        unread(
            "a_capability_answer_that_is_a_list",
            "Telnyx's answer is no JSON object",
        ),
        no_json("a_capability_answer_that_is_no_json"),
    ],
    by_its_own_rule: &[lost("refused"), lost("lost_midway")],
};

#[tokio::test]
async fn every_send_and_check_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    NAMED.set_apart(&fixture);
    let (as_python, named) = replayed_or_named::<TelnyxRcs>(&fixture, &NAMED).await;
    assert_eq!((as_python, named), (85, 11));
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_python_did_not_do() {
    let fixture = Fixture::read(FIXTURE);
    refuses::<TelnyxRcs>(&fixture, "a_text_message", &RESULT).await;
    refuses::<TelnyxRcs>(&fixture, "a_message_carried_over_sms", &CHANNEL).await;
    refuses::<TelnyxRcs>(&fixture, "a_text_message", &MEASURES).await;
    refuses::<TelnyxRcs>(&fixture, "a_message_with_no_fallback", &REQUEST).await;
    refuses::<TelnyxRcs>(&fixture, "a_number_that_takes_rcs", &CAPABLE).await;
    refuses::<TelnyxRcs>(&fixture, "a_number_not_in_e164", &ASKED).await;
    refuses::<TelnyxRcs>(&fixture, "a_number_not_in_e164", &REQUEST[3..]).await;
    refuses::<TelnyxRcs>(&fixture, "a_host_over_http_elsewhere", &UNBUILT).await;
    let agentless = "a_configuration_without_an_agent";
    refuses::<TelnyxRcs>(&fixture, agentless, &UNBUILT).await;
}

/// What the provider's `verify_signature` decides of a signature case's
/// request, its clock stopped at the fixture's.
fn verified(case: &Check) -> Option<Value> {
    let config: TelnyxRcsConfig = serde_json::from_value(case.config.clone()).unwrap();
    let public_key = case.config["public_key"].as_str().map(str::to_owned);
    let provider = TelnyxRcs::new(config, TelnyxRcsOptions { public_key }).unwrap();
    let signed = case.signed();
    let mut options = TelnyxVerifyOptions {
        timestamp: signed.timestamp.clone(),
        ..TelnyxVerifyOptions::default()
    };
    if let Some(window) = signed.tolerance_seconds {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a fixture's window, whole seconds from zero up"
        )]
        let window = window as u64;
        options.tolerance_seconds = window;
    }
    let signature = signed.signature.as_deref().unwrap_or_default();
    let decision = provider.verify_signature_at(&signed.payload(), signature, options, CLOCK);
    case.call.eq("verify_signature").then(|| decided(decision))
}

/// What the parser, strict and not, makes of an inbound case's payload.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the webhook replay takes none for a call not ported: every call here is"
)]
fn received(case: &Check) -> Option<Value> {
    let received = case.received();
    let (payload, channel_id) = (&received.payload, &received.channel_id);
    let strict = ParseTelnyxWebhookOptions::default();
    let lenient = ParseTelnyxWebhookOptions { strict: false };
    Some(json!({
        "parse": parsed(parse_telnyx_rcs_webhook(payload, channel_id, strict).map(Some)),
        "parse_not_strict": parsed(
            parse_telnyx_rcs_webhook(payload, channel_id, lenient).map(Some)
        ),
    }))
}

/// Why a timestamp is read as ASCII digits.
const ASCII_TIMESTAMP: &str = "Python's int() reads white space around a timestamp, a sign, \
     underscores between its digits and the digits of every script. The provider reads ASCII \
     digits alone, as Telnyx writes them (HITL 8ab11c41, RMK-2284).";

/// Why a signature is read as canonical base64.
const CANONICAL_BASE64: &str = "Python's b64decode leaves out the characters outside its \
     alphabet before decoding. The provider reads canonical base64 alone (HITL 8ab11c41, \
     RMK-2284).";

/// The signature cases decided otherwise than Python: the SMS provider's.
const SIGNATURES_NAMED: webhook::Named = webhook::Named {
    questioned_otherwise: &[
        (
            "a_timestamp_and_underscores",
            ASCII_TIMESTAMP,
            &["result is false"],
        ),
        (
            "a_signature_and_characters_outside_base64",
            CANONICAL_BASE64,
            &["result is false"],
        ),
    ],
    by_its_own_rule: &[
        (
            "a_timestamp_of_arabic_indic_digits",
            ASCII_TIMESTAMP,
            &["result is false"],
        ),
        (
            "a_timestamp_and_spaces",
            ASCII_TIMESTAMP,
            &["result is false"],
        ),
        (
            "a_timestamp_and_a_plus_sign",
            ASCII_TIMESTAMP,
            &["result is false"],
        ),
    ],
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
    assert_eq!((as_python, named), (35, 5));
}

#[test]
fn every_webhook_is_read_as_python() {
    let checks = Checks::read(INBOUND);
    INBOUND_NAMED.set_apart(&checks);
    let (as_python, named) = webhook::replayed_or_named(&checks, &INBOUND_NAMED, received);
    assert_eq!((as_python, named), (37, 0));
}

// The replay compares what it says it compares: each wrong refused.
#[test]
fn the_webhook_replay_refuses_what_python_did_not_do() {
    let signatures = Checks::read(SIGNATURES);
    webhook::refuses(&signatures, "a_valid_signature", verified, &SIGNATURE);
    webhook::refuses(&signatures, "no_public_key", verified, &FAILURE);
    let inbound = Checks::read(INBOUND);
    webhook::refuses(&inbound, "a_picture_and_a_file", received, &MESSAGE);
    let malformed = "a_sender_that_is_text";
    webhook::refuses(&inbound, malformed, received, &READ_FAILURE[..1]);
}
