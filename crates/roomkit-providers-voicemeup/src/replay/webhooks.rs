//! The VoiceMeUp signature check and webhook readers held to the cases
//! captured on RoomKit's Python (`tests/fixtures/python_voicemeup_sms_signature_cases.json`,
//! `tests/fixtures/python_voicemeup_sms_inbound_cases.json`, written by
//! `scripts/generate_voicemeup_sms_cases.py` from
//! `scripts/voicemeup_sms_signature_cases.py` and
//! `scripts/voicemeup_sms_inbound_cases.py`): the same decision, the same
//! message and the same meta given, and the same steps of the webhooks one
//! provider parses one after the other.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use roomkit::providers::sms::{SmsProvider, VerifySignatureOptions};
use roomkit_core::model::InboundMessage;
use roomkit_providers_client::harness::sms::webhook::{
    Check, Checks, FAILURE, MESSAGE, META, Named, OnTimeout, STEPS, Step, decided, handed,
    held_to_its_entry, parsed, read, refuses, replayed_or_named, steps,
};
use serde_json::{Value, json};
use tokio::runtime::Builder;

use crate::{
    ConfigureMmsOptions, OnMmsTimeout, VoiceMeUpConfig, VoiceMeUpSms, extract_voicemeup_meta,
};

const SIGNATURES: &str =
    include_str!("../../tests/fixtures/python_voicemeup_sms_signature_cases.json");
const INBOUND: &str = include_str!("../../tests/fixtures/python_voicemeup_sms_inbound_cases.json");

/// The messages a case's callback was handed.
type Kept = Arc<Mutex<Vec<InboundMessage>>>;

/// The provider of a case's configuration.
fn provider_of(case: &Check) -> VoiceMeUpSms {
    let config: VoiceMeUpConfig = serde_json::from_value(case.config.clone()).unwrap();
    VoiceMeUpSms::new(config).unwrap()
}

/// What the interface's `verify_signature` decides of a signature case's
/// request: VoiceMeUp's provider checks none, as Python's.
fn verified(case: &Check) -> Option<Value> {
    let provider = provider_of(case);
    let signed = case.signed();
    let options = VerifySignatureOptions {
        timestamp: signed.timestamp.clone(),
    };
    let signature = signed.signature.as_deref().unwrap_or_default();
    let decision = SmsProvider::verify_signature(&provider, &signed.payload(), signature, options);
    // Every signature case is replayed: none is of a call the crate lacks.
    case.call.eq("verify_signature").then(|| decided(decision))
}

/// What the provider and the reader make of an inbound case's payload, or
/// of a case's steps; for a case of `extract_sms_meta`, nothing: Rust has
/// no reader by a vendor's name: the Python package has it.
fn received(case: &Check) -> Option<Value> {
    match case.call.as_str() {
        "inbound" => {
            let received = case.received();
            let (payload, channel_id) = (&received.payload, &received.channel_id);
            // Parsed with no runtime running, as Python's case is with no
            // event loop.
            let provider = provider_of(case);
            Some(json!({
                "parse": parsed(provider.parse_inbound(payload, channel_id)),
                "meta": read(extract_voicemeup_meta(payload), channel_id),
            }))
        }
        "parse_inbound_steps" => Some(stepped(case)),
        "extract_sms_meta" => None,
        other => panic!("{}: an unknown call {other}", case.name),
    }
}

/// What one provider gives of a case's steps, run on one runtime whose
/// clock moves only when nothing else can run: a wait of twice the timeout
/// lets every timer the steps before it started run out, and its callback
/// end, first. A step parsed before the runtime runs is parsed outside it.
fn stepped(case: &Check) -> Value {
    let provider = provider_of(case);
    let stepped = case.stepped();
    let kept = Kept::default();
    let mut timeout_seconds = ConfigureMmsOptions::default().timeout_seconds;
    if let Some(configured) = &stepped.configure_mms {
        timeout_seconds = configured.timeout_seconds;
        provider.configure_mms(ConfigureMmsOptions {
            timeout_seconds,
            on_timeout: configured.on_timeout.map(|kind| keeping(kind, &kept)),
        });
    }
    let runtime = Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    let past_the_timeout = Duration::from_secs_f64(2.0 * timeout_seconds);
    let given = stepped.steps.iter().map(|step| match step {
        Step::Parse(step) if !step.running_loop => {
            parsed(provider.parse_inbound(&step.parse, &step.channel_id))
        }
        Step::Parse(step) => runtime
            .block_on(async { parsed(provider.parse_inbound(&step.parse, &step.channel_id)) }),
        Step::Wait(_) => {
            runtime.block_on(async { tokio::time::sleep(past_the_timeout).await });
            let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
            handed(&std::mem::take(&mut *kept))
        }
    });
    steps(given.collect())
}

/// The callback of `kind`, keeping each message it is handed in `kept`, as
/// Python's case's: once awaited for a coroutine function, before it
/// returns for a function.
fn keeping(kind: OnTimeout, kept: &Kept) -> OnMmsTimeout {
    let kept = Arc::clone(kept);
    let keep = move |kept: &Kept, message| {
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.push(message);
    };
    match kind {
        OnTimeout::Async => Arc::new(move |message| {
            let kept = Arc::clone(&kept);
            Box::pin(async move { keep(&kept, message) })
        }),
        OnTimeout::Sync => Arc::new(move |message| {
            keep(&kept, message);
            Box::pin(std::future::ready(()))
        }),
    }
}

/// Why a time is written in UTC.
const UTC: &str = "Python's meta keeps the time as written, its offset or its lack of a zone. \
     RoomKit's Rust WebhookMeta holds a UTC instant, written in UTC; a time of no zone, which \
     VoiceMeUp writes, is read as UTC, as the core reads Python's for a status (HITL c0678069: \
     kept for now, the core to keep the time as written later).";

/// The differences of a time written in UTC.
const AS_UTC: &[&str] = &[
    "meta.fields.timestamp is ",
    "meta.to_inbound.message.metadata.timestamp is ",
];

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
    questioned_otherwise: &[
        ("an_outbound_message", UTC, AS_UTC),
        ("a_wrapper", UTC, AS_UTC),
        ("a_wrapper_in_capitals", UTC, AS_UTC),
    ],
    by_its_own_rule: &[
        ("a_text_message", UTC, AS_UTC),
        ("an_empty_message", UTC, AS_UTC),
        ("no_message", UTC, AS_UTC),
        ("no_hash", UTC, AS_UTC),
        ("no_sender", UTC, AS_UTC),
        ("a_sender_in_e164", UTC, AS_UTC),
        ("no_direction", UTC, AS_UTC),
        ("a_picture", UTC, AS_UTC),
        ("a_picture_and_its_text", UTC, AS_UTC),
        ("the_legacy_attachment_fields", UTC, AS_UTC),
        ("both_attachment_fields", UTC, AS_UTC),
        ("a_picture_without_its_type", UTC, AS_UTC),
        ("an_empty_attachment", UTC, AS_UTC),
        ("a_time_with_an_offset", UTC, AS_UTC),
        (
            "a_message_that_is_null",
            NO_TEXT,
            &["meta: a failure where Python answers: VoiceMeUp's message is no text"],
        ),
        (
            "a_sender_that_is_a_number",
            NO_TEXT,
            &["meta: a failure where Python answers: VoiceMeUp's source_number is no text"],
        ),
        (
            "a_hash_that_is_a_number",
            NO_TEXT,
            &["meta: a failure where Python answers: VoiceMeUp's sms_hash is no text"],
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
    assert_eq!((as_python, named), (2, 0));
}

#[test]
fn every_webhook_is_read_as_python() {
    let checks = Checks::read(INBOUND);
    INBOUND_NAMED.set_apart(&checks);
    let (as_python, named) = replayed_or_named(&checks, &INBOUND_NAMED, received);
    assert_eq!((as_python, named), (23, 23));
}

// The replay compares what it says it compares: each wrong refused.
#[test]
fn the_webhook_replay_refuses_what_python_did_not_do() {
    let signatures = Checks::read(SIGNATURES);
    refuses(&signatures, "a_signature", verified, &FAILURE);
    let inbound = Checks::read(INBOUND);
    refuses(&inbound, "a_time_in_iso_8601", received, &MESSAGE);
    refuses(&inbound, "a_time_in_iso_8601", received, &META);
    refuses(&inbound, "a_split_mms", received, &STEPS);
    refuses(&inbound, "a_wrapper_alone", received, &STEPS);
    held_to_its_entry(&inbound, &INBOUND_NAMED, "a_text_message", received);
}
