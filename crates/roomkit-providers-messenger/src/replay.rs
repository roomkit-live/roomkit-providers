//! The Messenger provider held to the cases captured on RoomKit's Python
//! `FacebookMessengerProvider` (`tests/fixtures/python_messenger_cases.json`,
//! `python_messenger_signature_cases.json` and
//! `python_messenger_inbound_cases.json`, written by
//! `scripts/generate_messenger_cases.py`): the same request sent, the same
//! result given, the same decision of a signature, the same messages read
//! of a webhook.

use std::net::SocketAddr;

use roomkit::providers::messenger::MessengerProvider;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::RoomEvent;
use roomkit_providers_client::Client;
use roomkit_providers_client::harness::messenger::{
    Delivers, MEASURES, RESULT, Sent, UNBUILT, refuses, replayed_or_named,
};
use roomkit_providers_client::harness::named::{Does, Entry, Instead, Named, Says, fails};
use roomkit_providers_client::harness::self_test::REQUEST;
use roomkit_providers_client::harness::sms::webhook::{
    self, Check, Checks, FAILURE, READ_FAILURE, SIGNATURE, decided, parsed_all,
};
use roomkit_providers_client::harness::{Fixture, Replays};
use serde_json::{Value, json};

use crate::{FacebookMessenger, MessengerConfig, parse_messenger_webhook};

const FIXTURE: &str = include_str!("../tests/fixtures/python_messenger_cases.json");
const SIGNATURES: &str = include_str!("../tests/fixtures/python_messenger_signature_cases.json");
const INBOUND: &str = include_str!("../tests/fixtures/python_messenger_inbound_cases.json");

impl Replays for FacebookMessenger {
    const KEY_HEADER: &'static str = "authorization";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let config: MessengerConfig =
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

impl Delivers for FacebookMessenger {
    const KEY: &'static str = "page_access_token";

    fn delivered<'a>(&'a self, event: &'a RoomEvent, to: &'a str) -> Sent<'a> {
        Box::pin(async move {
            let sent = MessengerProvider::send(self, event, to).await;
            sent.map_err(|error| match error.downcast::<ProviderError>() {
                Ok(error) => *error,
                Err(other) => {
                    ProviderError::new(other.to_string(), ProviderErrorOptions::default())
                }
            })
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
const PYTHON_READER: &str = "Python lets its own reader's error out of send: json's \
     JSONDecodeError, an AttributeError of an answer that is no dict, pydantic's \
     ValidationError of a message_id that is no text. The provider fails with its own words, \
     which say what it could not read.";

/// A named case of an answer of success the provider cannot read, and what
/// it says of it.
const fn unread(name: &'static str, says: &'static str) -> Entry {
    (name, PYTHON_READER, &["a "], fails(None, false, says))
}

/// A named case of an answer of success that is no JSON.
const fn no_json(name: &'static str) -> Entry {
    let says = Says::Holding("the Send API's answer is no JSON: ");
    let does = Does::Fails(None, false, None, says);
    (name, PYTHON_READER, &["a "], Instead { requests: 1, does })
}

/// Why a refusal that repeats the token is handed on without it.
const KEY_REPEATED: &str = "Python's result copies the refusal's message into its data as \
     the Graph API wrote it, the page access token included. The provider hands it on with \
     the mark in the token's place, as every failure of this repository leaves without a \
     secret (RMK-1868).";

/// Why a `data:` URI of text is uploaded otherwise than Python.
const TEXT_DATA_URI: &str = "roomkit-rs, at the revision this workspace pins, reads every \
     data: URI's payload as base64, where RoomKit's Python reads one its header does not mark \
     ;base64 as percent-encoded text (RFC 2397). roomkit-rs reads it so since RMK-2407: the \
     bump of the pin to it replays these cases as Python.";

/// The send cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[(
        "a_refusal_that_repeats_the_token",
        KEY_REPEATED,
        &["the result"],
        Instead {
            requests: 1,
            does: Does::Delivers(false, Some("graph_190")),
        },
    )],
    only_python: &[
        unread(
            "a_message_id_that_is_no_text",
            "the Send API's message_id is no text",
        ),
        unread(
            "an_answer_that_is_a_list",
            "the Send API's answer is no JSON object",
        ),
        no_json("an_answer_that_is_no_json"),
        no_json("an_empty_answer"),
    ],
    by_its_own_rule: &[
        lost("refused"),
        lost("lost_midway"),
        (
            "a_data_uri_of_percent_encoded_text",
            TEXT_DATA_URI,
            &[
                "0 requests sent, where Python sent 1",
                "the measures",
                "the result",
            ],
            Instead {
                requests: 0,
                does: Does::Delivers(false, Some("invalid_media")),
            },
        ),
        (
            "a_data_uri_of_text_that_reads_as_base64",
            TEXT_DATA_URI,
            &["request 0: its body"],
            Instead {
                requests: 1,
                does: Does::Delivers(true, None),
            },
        ),
    ],
};

#[tokio::test]
async fn every_send_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    NAMED.set_apart(&fixture);
    let (as_python, named) = replayed_or_named::<FacebookMessenger>(&fixture, &NAMED).await;
    assert_eq!((as_python, named), (70, 9));
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_python_did_not_do() {
    let fixture = Fixture::read(FIXTURE);
    refuses::<FacebookMessenger>(&fixture, "a_text_message", &RESULT).await;
    refuses::<FacebookMessenger>(&fixture, "a_text_message", &MEASURES).await;
    refuses::<FacebookMessenger>(&fixture, "a_text_message", &REQUEST).await;
    refuses::<FacebookMessenger>(&fixture, "a_host_over_http_elsewhere", &UNBUILT).await;
    let tokenless = "a_configuration_without_a_token";
    refuses::<FacebookMessenger>(&fixture, tokenless, &UNBUILT).await;
}

/// What the provider's `verify_signature` decides of a signature case's
/// request.
fn verified(case: &Check) -> Option<Value> {
    let config: MessengerConfig = serde_json::from_value(case.config.clone()).unwrap();
    let provider = FacebookMessenger::new(config).unwrap();
    let signed = case.signed();
    let signature = signed.signature.as_deref().unwrap_or_default();
    let decision = provider.verify_signature(&signed.payload(), signature);
    case.call.eq("verify_signature").then(|| decided(decision))
}

/// What the parser makes of an inbound case's payload.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the webhook replay takes none for a call not ported: every call here is"
)]
fn received(case: &Check) -> Option<Value> {
    let received = case.received();
    let read = parse_messenger_webhook(&received.payload, &received.channel_id);
    Some(json!({ "parse": parsed_all(read) }))
}

/// The signature cases decided otherwise than Python: none.
const SIGNATURES_NAMED: webhook::Named = webhook::Named {
    questioned_otherwise: &[],
    by_its_own_rule: &[],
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
    assert_eq!((as_python, named), (14, 0));
}

#[test]
fn every_webhook_is_read_as_python() {
    let checks = Checks::read(INBOUND);
    INBOUND_NAMED.set_apart(&checks);
    let (as_python, named) = webhook::replayed_or_named(&checks, &INBOUND_NAMED, received);
    assert_eq!((as_python, named), (28, 0));
}

// The replay compares what it says it compares: each wrong refused.
#[test]
fn the_webhook_replay_refuses_what_python_did_not_do() {
    let signatures = Checks::read(SIGNATURES);
    webhook::refuses(&signatures, "a_valid_signature", verified, &SIGNATURE);
    webhook::refuses(&signatures, "no_app_secret", verified, &FAILURE);
    let inbound = Checks::read(INBOUND);
    let malformed = "a_text_that_is_a_number";
    webhook::refuses(&inbound, malformed, received, &READ_FAILURE[..1]);
}
