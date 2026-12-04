//! The Telnyx SMS provider held to the cases captured on RoomKit's Python
//! `TelnyxSMSProvider` (`tests/fixtures/python_telnyx_sms_cases.json`,
//! written by `scripts/generate_telnyx_sms_cases.py` from
//! `scripts/telnyx_sms_cases.py`): the same request sent, the same result
//! given. Its signature check and its webhook readers are held to theirs
//! in [`webhooks`].

mod rcs;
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

use crate::{TelnyxConfig, TelnyxSms, TelnyxSmsOptions};

const FIXTURE: &str = include_str!("../tests/fixtures/python_telnyx_sms_cases.json");

impl Replays for TelnyxSms {
    const KEY_HEADER: &'static str = "authorization";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let config: TelnyxConfig = serde_json::from_value(config.clone()).map_err(|refused| {
            ProviderError::new(refused.to_string(), ProviderErrorOptions::default())
        })?;
        Self::new(config, TelnyxSmsOptions::default())
    }

    fn client(&mut self) -> &mut Client {
        &mut self.client
    }

    fn point_at(&mut self, fake: SocketAddr) {
        Self::point_at(self, fake);
    }
}

impl Delivers for TelnyxSms {
    const KEY: &'static str = "api_key";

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
     JSONDecodeError, an AttributeError of an answer or a data that is no dict, pydantic's \
     ValidationError of an id that is no text. The provider fails with its own words, which \
     say what it could not read.";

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

/// What the provider does of a refusal that repeats the API key: one
/// request, a failed result in Telnyx's code.
const KEY_KEPT_OUT: Instead = Instead {
    requests: 1,
    does: Does::Delivers(false, Some("telnyx_10009")),
};

/// The cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[(
        "a_refusal_that_repeats_the_key",
        KEY_REPEATED,
        &["the result"],
        KEY_KEPT_OUT,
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
    ],
    by_its_own_rule: &[lost("refused"), lost("lost_midway")],
};

#[tokio::test]
async fn every_send_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    NAMED.set_apart(&fixture);
    let (as_python, named) = replayed_or_named::<TelnyxSms>(&fixture, &NAMED).await;
    assert_eq!((as_python, named), (63, 8));
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_python_did_not_do() {
    let fixture = Fixture::read(FIXTURE);
    refuses::<TelnyxSms>(&fixture, "a_text_message", &RESULT).await;
    refuses::<TelnyxSms>(&fixture, "a_text_message", &MEASURES).await;
    refuses::<TelnyxSms>(&fixture, "a_text_message", &REQUEST).await;
    refuses::<TelnyxSms>(&fixture, "a_host_over_http_elsewhere", &UNBUILT).await;
}
