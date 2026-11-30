//! The Sinch signature check and webhook readers held to the cases
//! captured on RoomKit's Python (`tests/fixtures/python_sinch_sms_signature_cases.json`,
//! `tests/fixtures/python_sinch_sms_inbound_cases.json`, written by
//! `scripts/generate_sinch_sms_cases.py` from
//! `scripts/sinch_sms_signature_cases.py` and
//! `scripts/sinch_sms_inbound_cases.py`): the same decision, the same
//! message and the same meta given.

use roomkit::providers::sms::{SmsProvider, VerifySignatureOptions};
use roomkit_providers_client::harness::sms::webhook::{
    Check, Checks, FAILURE, MESSAGE, META, Named, READ_FAILURE, SIGNATURE, decided,
    held_to_its_entry, parsed, read, refuses, replayed_or_named,
};
use serde_json::{Value, json};

use crate::{SinchConfig, SinchSms, extract_sinch_meta, parse_sinch_webhook};

const SIGNATURES: &str = include_str!("../../tests/fixtures/python_sinch_sms_signature_cases.json");
const INBOUND: &str = include_str!("../../tests/fixtures/python_sinch_sms_inbound_cases.json");

/// What the provider's `verify_signature` decides of a signature case's
/// request.
fn verified(case: &Check) -> Option<Value> {
    let config: SinchConfig = serde_json::from_value(case.config.clone()).unwrap();
    let provider = SinchSms::new(config).unwrap();
    let signed = case.signed();
    let options = VerifySignatureOptions {
        timestamp: signed.timestamp.clone(),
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
            "parse": parsed(parse_sinch_webhook(payload, channel_id).map(Some)),
            "meta": read(extract_sinch_meta(payload), channel_id),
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

/// Why a sender of digits beyond ASCII gets no `+`.
const ASCII_DIGITS: &str = "Python's parser puts a + before any sender str.isdigit() reads \
     as digits, which takes the digits of every script and superscripts. The provider puts \
     it before ASCII digits alone, the MSISDN Sinch writes without its +.";

/// Why a time is written in UTC.
const UTC: &str = "Python's meta keeps the time as written, its offset or its lack of a zone. \
     RoomKit's Rust WebhookMeta holds a UTC instant, written in UTC; a time of no zone is read \
     as UTC, as the core reads Python's for a status.";

/// The webhook cases given otherwise than Python.
const INBOUND_NAMED: Named = Named {
    questioned_otherwise: &[
        (
            "a_sender_of_arabic_indic_digits",
            ASCII_DIGITS,
            &["parse.message.sender_id is "],
        ),
        (
            "a_sender_that_is_a_number",
            NO_TEXT,
            &["meta: a failure where Python answers: Sinch's from is no text"],
        ),
    ],
    by_its_own_rule: &[
        (
            "a_sender_of_superscript_digits",
            ASCII_DIGITS,
            &["parse.message.sender_id is "],
        ),
        (
            "a_time_without_a_zone",
            UTC,
            &[
                "meta.fields.timestamp is ",
                "meta.to_inbound.message.metadata.timestamp is ",
            ],
        ),
        (
            "a_time_with_an_offset",
            UTC,
            &[
                "meta.fields.timestamp is ",
                "meta.to_inbound.message.metadata.timestamp is ",
            ],
        ),
        (
            "a_body_that_is_null",
            NO_TEXT,
            &["meta: a failure where Python answers: Sinch's body is no text"],
        ),
        (
            "a_body_that_is_an_object",
            NO_TEXT,
            &["meta: a failure where Python answers: Sinch's body is no text"],
        ),
        (
            "an_id_that_is_a_number",
            NO_TEXT,
            &["meta: a failure where Python answers: Sinch's id is no text"],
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
    ],
};

/// No signature case is decided otherwise than Python.
const SIGNATURES_NAMED: Named = Named {
    questioned_otherwise: &[],
    by_its_own_rule: &[],
    not_ported: &[],
};

#[test]
fn every_signature_is_decided_as_python() {
    let checks = Checks::read(SIGNATURES);
    SIGNATURES_NAMED.set_apart(&checks);
    let (as_python, named) = replayed_or_named(&checks, &SIGNATURES_NAMED, verified);
    assert_eq!((as_python, named), (16, 0));
}

#[test]
fn every_webhook_is_read_as_python() {
    let checks = Checks::read(INBOUND);
    INBOUND_NAMED.set_apart(&checks);
    let (as_python, named) = replayed_or_named(&checks, &INBOUND_NAMED, received);
    assert_eq!((as_python, named), (25, 11));
}

// The replay compares what it says it compares: each wrong refused.
#[test]
fn the_webhook_replay_refuses_what_python_did_not_do() {
    let signatures = Checks::read(SIGNATURES);
    refuses(&signatures, "a_valid_signature", verified, &SIGNATURE);
    refuses(&signatures, "a_tampered_body", verified, &SIGNATURE);
    refuses(&signatures, "no_webhook_secret", verified, &FAILURE);
    let inbound = Checks::read(INBOUND);
    refuses(&inbound, "a_picture_and_its_text", received, &MESSAGE);
    refuses(&inbound, "a_picture_and_its_text", received, &META);
    refuses(&inbound, "media_that_is_null", received, &READ_FAILURE);
    held_to_its_entry(&inbound, &INBOUND_NAMED, "a_body_that_is_null", received);
}
