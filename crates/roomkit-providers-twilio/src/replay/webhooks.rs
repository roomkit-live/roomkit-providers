//! The Twilio signature check and webhook readers held to the cases
//! captured on RoomKit's Python (`tests/fixtures/python_twilio_sms_signature_cases.json`,
//! `tests/fixtures/python_twilio_sms_inbound_cases.json`, written by
//! `scripts/generate_twilio_sms_cases.py` from
//! `scripts/twilio_sms_signature_cases.py` and
//! `scripts/twilio_sms_inbound_cases.py`): the same decision, the same
//! message and the same meta given.

use roomkit::providers::sms::{SmsProvider, VerifySignatureOptions};
use roomkit_providers_client::harness::sms::webhook::{
    Check, Checks, FAILURE, MESSAGE, META, Named, READ_FAILURE, SIGNATURE, decided,
    held_to_its_entry, parsed, read, refuses, replayed_or_named,
};
use serde_json::{Value, json};

use crate::{
    TwilioConfig, TwilioSms, TwilioVerifyOptions, extract_twilio_meta, parse_twilio_webhook,
};

const SIGNATURES: &str =
    include_str!("../../tests/fixtures/python_twilio_sms_signature_cases.json");
const INBOUND: &str = include_str!("../../tests/fixtures/python_twilio_sms_inbound_cases.json");

/// What the provider's `verify_signature` decides of a signature case's
/// request, told the URL the case names.
fn verified(case: &Check) -> Option<Value> {
    let config: TwilioConfig = serde_json::from_value(case.config.clone()).unwrap();
    let provider = TwilioSms::new(config).unwrap();
    let signed = case.signed();
    let options = TwilioVerifyOptions {
        timestamp: signed.timestamp.clone(),
        url: signed.url.clone(),
    };
    let signature = signed.signature.as_deref().unwrap_or_default();
    let decision = provider.verify_signature(&signed.payload(), signature, options);
    // Every signature case is replayed: none is of a call the crate lacks.
    case.call.eq("verify_signature").then(|| decided(decision))
}

/// What the parser and the reader make of an inbound case's payload; for a
/// case of `extract_sms_meta`, nothing: Rust has no reader by a vendor's
/// name: the Python package has it.
fn received(case: &Check) -> Option<Value> {
    let received = case.received();
    let (payload, channel_id) = (&received.payload, &received.channel_id);
    match case.call.as_str() {
        "inbound" => Some(json!({
            "parse": parsed(parse_twilio_webhook(payload, channel_id).map(Some)),
            "meta": read(extract_twilio_meta(payload), channel_id),
        })),
        "extract_sms_meta" => None,
        other => panic!("{}: an unknown call {other}", case.name),
    }
}

/// Why a field that holds no text is refused by the reader.
const NO_TEXT: &str = "Python's WebhookMeta is a dataclass that keeps any value of a field; \
     its conversions refuse it later, pydantic's ValidationError. Rust's WebhookMeta holds \
     its sender, its text and its id as texts: the reader refuses the field itself. The \
     parser fails as Python's does.";

/// Why the cases of `extract_sms_meta` are not replayed.
const NO_DISPATCHER: &str = "Python's extract_sms_meta reads a payload by a vendor's name, \
     over the four SMS vendors. It lives in the Python package alone, over the vendors' \
     readers, and is replayed there (HITL 88749f1a): in Rust, each vendor's reader is \
     called by its name.";

/// The webhook cases given otherwise than Python.
const INBOUND_NAMED: Named = Named {
    questioned_otherwise: &[],
    by_its_own_rule: &[
        (
            "a_body_that_is_null",
            NO_TEXT,
            &["meta: a failure where Python answers: Twilio's Body is no text"],
        ),
        (
            "a_sender_that_is_null",
            NO_TEXT,
            &["meta: a failure where Python answers: Twilio's From is no text"],
        ),
        (
            "a_message_sid_that_is_a_number",
            NO_TEXT,
            &["meta: a failure where Python answers: Twilio's MessageSid is no text"],
        ),
    ],
    not_ported: &[
        (
            "the_provider_s_name",
            NO_DISPATCHER,
            &["the call extract_sms_meta is not ported"],
        ),
        (
            "the_provider_s_name_capitalized",
            NO_DISPATCHER,
            &["the call extract_sms_meta is not ported"],
        ),
        (
            "the_provider_s_name_in_capitals",
            NO_DISPATCHER,
            &["the call extract_sms_meta is not ported"],
        ),
        (
            "the_provider_s_name_and_a_space",
            NO_DISPATCHER,
            &["the call extract_sms_meta is not ported"],
        ),
        (
            "an_unknown_provider",
            NO_DISPATCHER,
            &["the call extract_sms_meta is not ported"],
        ),
        (
            "an_empty_provider_name",
            NO_DISPATCHER,
            &["the call extract_sms_meta is not ported"],
        ),
    ],
};

/// Why a JSON body must be the one its URL's hash names.
const BODY_HASH: &str = "Python's check reads no bodySHA256, so any JSON body verifies with \
     the signature of its URL. The provider checks that the body is the one the URL's \
     bodySHA256 names, as Twilio signs a JSON body (HITL 8ab11c41, RMK-2284); these cases' \
     hash names no body.";

/// The signature cases decided otherwise than Python.
const SIGNATURES_NAMED: Named = Named {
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

#[test]
fn every_signature_is_decided_as_python() {
    let checks = Checks::read(SIGNATURES);
    SIGNATURES_NAMED.set_apart(&checks);
    let (as_python, named) = replayed_or_named(&checks, &SIGNATURES_NAMED, verified);
    assert_eq!((as_python, named), (29, 2));
}

#[test]
fn every_webhook_is_read_as_python() {
    let checks = Checks::read(INBOUND);
    INBOUND_NAMED.set_apart(&checks);
    let (as_python, named) = replayed_or_named(&checks, &INBOUND_NAMED, received);
    assert_eq!((as_python, named), (25, 9));
}

// Python's verify_signature(payload, signature, timestamp), told no URL,
// answers false: so does the interface's, of a signature valid with it.
#[test]
fn the_check_told_no_url_verifies_nothing() {
    let checks = Checks::read(SIGNATURES);
    let case = checks.case("a_valid_signature");
    assert_eq!(verified(case), Some(json!({"result": true})));
    let config: TwilioConfig = serde_json::from_value(case.config.clone()).unwrap();
    let provider = TwilioSms::new(config).unwrap();
    let signed = case.signed();
    let signature = signed.signature.as_deref().unwrap_or_default();
    let options = VerifySignatureOptions::default();
    let decided = SmsProvider::verify_signature(&provider, &signed.payload(), signature, options);
    assert!(matches!(decided, Ok(false)), "{decided:?}");
}

// The replay compares what it says it compares: each wrong refused.
#[test]
fn the_webhook_replay_refuses_what_python_did_not_do() {
    let signatures = Checks::read(SIGNATURES);
    refuses(&signatures, "a_valid_signature", verified, &SIGNATURE);
    refuses(&signatures, "a_tampered_body", verified, &SIGNATURE);
    refuses(&signatures, "a_signature_beyond_ascii", verified, &FAILURE);
    let inbound = Checks::read(INBOUND);
    refuses(&inbound, "a_picture_and_its_text", received, &MESSAGE);
    refuses(&inbound, "a_picture_and_its_text", received, &META);
    refuses(
        &inbound,
        "a_count_that_is_no_number",
        received,
        &READ_FAILURE,
    );
    held_to_its_entry(&inbound, &INBOUND_NAMED, "a_body_that_is_null", received);
}
