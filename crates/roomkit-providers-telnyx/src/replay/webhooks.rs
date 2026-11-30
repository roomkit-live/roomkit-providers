//! The Telnyx signature check and webhook readers held to the cases
//! captured on RoomKit's Python (`tests/fixtures/python_telnyx_sms_signature_cases.json`,
//! `tests/fixtures/python_telnyx_sms_inbound_cases.json`, written by
//! `scripts/generate_telnyx_sms_cases.py` from
//! `scripts/telnyx_sms_signature_cases.py` and
//! `scripts/telnyx_sms_inbound_cases.py`): the same decision, the same
//! message and the same meta given.

use roomkit_providers_client::harness::sms::webhook::{
    Check, Checks, FAILURE, MESSAGE, META, Named, READ_FAILURE, SIGNATURE, decided,
    held_to_its_entry, parsed, read, refuses, replayed_or_named,
};
use serde_json::{Value, json};

use crate::{
    ParseTelnyxWebhookOptions, TelnyxConfig, TelnyxSms, TelnyxSmsOptions, TelnyxVerifyOptions,
    extract_telnyx_meta, parse_telnyx_webhook,
};

/// The fixture's clock, in seconds since 1970: 2026-01-01T00:00:00Z.
const CLOCK: f64 = 1_767_225_600.0;

const SIGNATURES: &str =
    include_str!("../../tests/fixtures/python_telnyx_sms_signature_cases.json");
const INBOUND: &str = include_str!("../../tests/fixtures/python_telnyx_sms_inbound_cases.json");

/// What the provider's `verify_signature` decides of a signature case's
/// request, its clock stopped at the fixture's.
fn verified(case: &Check) -> Option<Value> {
    let config: TelnyxConfig = serde_json::from_value(case.config.clone()).unwrap();
    let public_key = case.config["public_key"].as_str().map(str::to_owned);
    let provider = TelnyxSms::new(config, TelnyxSmsOptions { public_key }).unwrap();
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
        "inbound" => {
            let strict = ParseTelnyxWebhookOptions::default();
            let lenient = ParseTelnyxWebhookOptions { strict: false };
            Some(json!({
                "parse": parsed(parse_telnyx_webhook(payload, channel_id, strict).map(Some)),
                "parse_not_strict": parsed(
                    parse_telnyx_webhook(payload, channel_id, lenient).map(Some)
                ),
                "meta": read(extract_telnyx_meta(payload), channel_id),
            }))
        }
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

/// Why a time is written in UTC.
const UTC: &str = "Python's meta keeps the time as written, its offset or its lack of a zone. \
     RoomKit's Rust WebhookMeta holds a UTC instant, written in UTC; a time of no zone is read \
     as UTC, as the core reads Python's for a status.";

/// Why an error that is no object reads as none.
const ERROR_OF_NO_OBJECT: &str = "Python's to_status raises an AttributeError on a first error \
     that is no object. RoomKit's Rust core reads it as an error of no detail and gives the \
     status (questioned on RMK-2284).";

/// Why a timestamp is read of ASCII digits alone.
const ASCII_TIMESTAMP: &str = "Python's int() reads white space around a timestamp, a sign, \
     underscores between its digits and the digits of every script. The provider reads ASCII \
     digits alone, as Telnyx writes them (HITL 8ab11c41, RMK-2284).";

/// Why a signature is read as canonical base64.
const CANONICAL_BASE64: &str = "Python's b64decode leaves out the characters outside its \
     alphabet before decoding. The provider reads canonical base64 alone (HITL 8ab11c41, \
     RMK-2284).";

/// The webhook cases given otherwise than Python.
const INBOUND_NAMED: Named = Named {
    questioned_otherwise: &[],
    by_its_own_rule: &[
        (
            "a_time_without_a_zone",
            UTC,
            &[
                "meta.fields.timestamp is ",
                "meta.to_inbound.message.metadata.timestamp is ",
            ],
        ),
        (
            "a_text_that_is_null",
            NO_TEXT,
            &["meta: a failure where Python answers: Telnyx's text is no text"],
        ),
        (
            "an_outbound_event_type_that_is_a_list",
            NO_TEXT,
            &["meta: a failure where Python answers: Telnyx's event_type is no text"],
        ),
        (
            "a_failure_whose_error_is_no_object",
            ERROR_OF_NO_OBJECT,
            &["meta.to_status: an answer where Python fails"],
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

/// The signature cases decided otherwise than Python.
const SIGNATURES_NAMED: Named = Named {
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

#[test]
fn every_signature_is_decided_as_python() {
    let checks = Checks::read(SIGNATURES);
    SIGNATURES_NAMED.set_apart(&checks);
    let (as_python, named) = replayed_or_named(&checks, &SIGNATURES_NAMED, verified);
    assert_eq!((as_python, named), (35, 5));
}

#[test]
fn every_webhook_is_read_as_python() {
    let checks = Checks::read(INBOUND);
    INBOUND_NAMED.set_apart(&checks);
    let (as_python, named) = replayed_or_named(&checks, &INBOUND_NAMED, received);
    assert_eq!((as_python, named), (35, 7));
}

// The replay compares what it says it compares: each wrong refused.
#[test]
fn the_webhook_replay_refuses_what_python_did_not_do() {
    let signatures = Checks::read(SIGNATURES);
    refuses(&signatures, "a_valid_signature", verified, &SIGNATURE);
    refuses(&signatures, "a_tampered_body", verified, &SIGNATURE);
    refuses(&signatures, "no_public_key", verified, &FAILURE);
    let inbound = Checks::read(INBOUND);
    refuses(&inbound, "a_picture_and_its_text", received, &MESSAGE);
    refuses(&inbound, "a_picture_and_its_text", received, &META);
    refuses(&inbound, "data_that_is_null", received, &READ_FAILURE);
    held_to_its_entry(&inbound, &INBOUND_NAMED, "a_text_that_is_null", received);
}
