//! The VoiceMeUp SMS provider held to the cases captured on RoomKit's
//! Python `VoiceMeUpSMSProvider` (`tests/fixtures/python_voicemeup_sms_cases.json`,
//! written by `scripts/generate_voicemeup_sms_cases.py` from
//! `scripts/voicemeup_sms_cases.py`): the same requests sent, the same
//! result given.

mod webhooks;

use std::net::SocketAddr;

use roomkit::providers::sms::{SendOptions, SmsProvider};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::RoomEvent;
use roomkit_providers_client::Client;
use roomkit_providers_client::harness::named::{Does, Entry, Instead, Named, Says, fails};
use roomkit_providers_client::harness::self_test::REQUEST;
use roomkit_providers_client::harness::sms::{
    Delivers, MEASURES, RESULT, Sent, UNBUILT, refuses, replayed_or_named,
};
use roomkit_providers_client::harness::{Fixture, Replays};
use serde_json::Value;

use crate::{VoiceMeUpConfig, VoiceMeUpSms};

const FIXTURE: &str = include_str!("../tests/fixtures/python_voicemeup_sms_cases.json");

impl Replays for VoiceMeUpSms {
    // The token rides the form: no header carries it.
    const KEY_HEADER: &'static str = "authorization";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let config: VoiceMeUpConfig =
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

impl Delivers for VoiceMeUpSms {
    const KEY: &'static str = "auth_token";

    fn delivered<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
        from_: Option<&'a str>,
    ) -> Sent<'a> {
        let options = SendOptions {
            from_: from_.map(str::to_owned),
        };
        Box::pin(async move {
            let sent = SmsProvider::send(self, event, to, options).await;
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
     JSONDecodeError, an AttributeError of an answer, details or messages that are no \
     dict, pydantic's ValidationError of a hash or a code that is no text, a RuntimeError of \
     a text that cuts into no part. The provider fails with its own words, which \
     say what it could not read.";

/// A named case of an answer of success the provider cannot read, and what
/// it says of it.
const fn unread(name: &'static str, says: &'static str) -> Entry {
    (name, PYTHON_READER, &["a "], fails(None, false, says))
}

/// A named case of an answer of success that is no JSON.
const fn no_json(name: &'static str) -> Entry {
    let says = Says::Holding("VoiceMeUp's answer is no JSON: ");
    let does = Does::Fails(None, false, None, says);
    (name, PYTHON_READER, &["a "], Instead { requests: 1, does })
}

/// Why a refusal that repeats the auth token is handed on without it.
const KEY_REPEATED: &str = "Python's result copies the refusal's message into its data as \
     VoiceMeUp wrote it, the auth token included (questioned on RMK-2284). The provider hands \
     it on with the mark in the token's place, as every failure of this repository leaves \
     without a secret (RMK-1868).";

/// What the provider does of a refusal that repeats the auth token: one
/// request, a failed result in VoiceMeUp's code.
const KEY_KEPT_OUT: Instead = Instead {
    requests: 1,
    does: Does::Delivers(false, Some("invalid_credentials")),
};

/// The cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[(
        "an_error_that_repeats_the_key",
        KEY_REPEATED,
        &["the result"],
        KEY_KEPT_OUT,
    )],
    only_python: &[
        unread("a_hash_that_is_no_text", "VoiceMeUp's hash is no text"),
        unread(
            "an_error_code_that_is_no_text",
            "VoiceMeUp's error code is no text",
        ),
        unread(
            "details_that_are_null",
            "VoiceMeUp's response_details is no JSON object",
        ),
        unread(
            "messages_that_are_no_objects",
            "a message of VoiceMeUp's is no JSON object",
        ),
        unread(
            "an_answer_that_is_a_list",
            "VoiceMeUp's answer is no JSON object",
        ),
        no_json("an_answer_that_is_no_json"),
        (
            "a_second_part_answered_with_no_json",
            PYTHON_READER,
            &["a "],
            Instead {
                requests: 2,
                does: Does::Fails(
                    None,
                    false,
                    None,
                    Says::Holding("VoiceMeUp's answer is no JSON: "),
                ),
            },
        ),
        (
            "spaces_alone_over_1000_characters",
            PYTHON_READER,
            &["a "],
            Instead {
                requests: 0,
                does: Does::Fails(None, false, None, Says::Exactly("No segments to send")),
            },
        ),
    ],
    by_its_own_rule: &[lost("refused"), lost("lost_midway")],
};

#[tokio::test]
async fn every_send_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    NAMED.set_apart(&fixture);
    let (as_python, named) = replayed_or_named::<VoiceMeUpSms>(&fixture, &NAMED).await;
    assert_eq!((as_python, named), (65, 11));
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_python_did_not_do() {
    let fixture = Fixture::read(FIXTURE);
    refuses::<VoiceMeUpSms>(&fixture, "a_text_message", &RESULT).await;
    refuses::<VoiceMeUpSms>(&fixture, "a_text_message", &MEASURES).await;
    refuses::<VoiceMeUpSms>(&fixture, "a_text_message", &REQUEST).await;
    refuses::<VoiceMeUpSms>(&fixture, "a_host_over_http_elsewhere", &UNBUILT).await;
}
