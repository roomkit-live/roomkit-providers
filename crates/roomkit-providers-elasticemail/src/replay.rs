//! The Elastic Email provider held to the cases captured on RoomKit's Python
//! `ElasticEmailProvider` (`tests/fixtures/python_elasticemail_email_cases.json`,
//! written by `scripts/generate_elasticemail_email_cases.py` from
//! `scripts/elasticemail_email_cases.py`): the same request sent, the same
//! result given.

use std::net::SocketAddr;

use roomkit::providers::email::{EmailProvider, SendOptions};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::RoomEvent;
use roomkit_providers_client::Client;
use roomkit_providers_client::harness::email::{
    Delivers, MEASURES, RESULT, Sent, UNBUILT, refuses, replayed_or_named,
};
use roomkit_providers_client::harness::named::{Does, Entry, Instead, Named, Says, fails};
use roomkit_providers_client::harness::{Fixture, Replays};
use serde_json::Value;

use crate::{ElasticEmail, ElasticEmailConfig};

const FIXTURE: &str = include_str!("../tests/fixtures/python_elasticemail_email_cases.json");

impl Replays for ElasticEmail {
    // The key rides the form: no header carries it.
    const KEY_HEADER: &'static str = "authorization";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let config: ElasticEmailConfig =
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

impl Delivers for ElasticEmail {
    fn delivered<'a>(
        &'a self,
        event: &'a RoomEvent,
        to: &'a str,
        from_: Option<&'a str>,
        subject: Option<&'a str>,
    ) -> Sent<'a> {
        let options = SendOptions {
            from_: from_.map(str::to_owned),
            subject: subject.map(str::to_owned),
        };
        Box::pin(async move {
            let sent = EmailProvider::send(self, event, to, options).await;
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
     JSONDecodeError, an AttributeError of a member that is no dict, pydantic's \
     ValidationError of a member that is no text. The provider fails with its own words, \
     which say what it could not read.";

/// A named case of an answer of success the provider cannot read, and what
/// it says of it.
const fn unread(name: &'static str, says: &'static str) -> Entry {
    (name, PYTHON_READER, &["a "], fails(None, false, says))
}

/// Why a refusal that repeats the key is handed on without it.
const KEY_REPEATED: &str = "Python's result repeats the key the server's words hold. The \
     provider hands those words on with the mark in the key's place, as every failure of this \
     repository leaves without a secret (RMK-1868).";

/// What the provider does of a refusal that repeats the key: one request, a
/// failed result whose words hold the mark.
const KEY_KEPT_OUT: Instead = Instead {
    requests: 1,
    does: Does::Delivers(false, Some("Access denied for key [***].")),
};

/// Why a `data:` URI not marked base64 is refused.
const NOT_BASE64: &str = "Python reads the payload of a data: URI not marked base64 as \
     percent-encoded text, and attaches its bytes. The pinned roomkit-rs reads every payload \
     as base64: the provider refuses such a URI rather than attach the wrong bytes, until the \
     pin moves (RMK-2458).";

/// What the provider does of a `data:` URI not marked base64: no request, a
/// final refusal.
const REFUSED: Instead = Instead {
    requests: 0,
    does: Does::Delivers(false, Some("invalid_media")),
};

/// A named case of a `data:` URI not marked base64.
const fn not_base64(name: &'static str) -> Entry {
    (
        name,
        NOT_BASE64,
        &["0 requests sent", "the measures", "the result"],
        REFUSED,
    )
}

/// The cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[],
    only_python: &[
        unread(
            "a_transaction_that_is_no_text",
            "Elastic Email's transaction id is no text",
        ),
        unread(
            "data_that_is_null",
            "Elastic Email's data is no JSON object",
        ),
        unread(
            "data_that_is_a_list",
            "Elastic Email's data is no JSON object",
        ),
        unread(
            "a_refusal_whose_error_is_no_text",
            "Elastic Email's error is no text",
        ),
        unread(
            "an_answer_that_is_a_list",
            "Elastic Email's answer is no JSON object",
        ),
        (
            "an_answer_that_is_no_json",
            PYTHON_READER,
            &["a "],
            Instead {
                requests: 1,
                does: Does::Fails(
                    None,
                    false,
                    None,
                    Says::Holding("Elastic Email's answer is no JSON: "),
                ),
            },
        ),
        (
            "an_empty_answer",
            PYTHON_READER,
            &["a "],
            Instead {
                requests: 1,
                does: Does::Fails(
                    None,
                    false,
                    None,
                    Says::Holding("Elastic Email's answer is no JSON: "),
                ),
            },
        ),
    ],
    by_its_own_rule: &[
        lost("refused"),
        lost("lost_midway"),
        not_base64("a_data_uri_of_percent_encoded_text"),
        not_base64("a_data_uri_of_text_that_also_reads_as_base64"),
        (
            "a_refusal_that_repeats_the_key",
            KEY_REPEATED,
            &["the result"],
            KEY_KEPT_OUT,
        ),
    ],
};

#[tokio::test]
async fn every_send_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    NAMED.set_apart(&fixture);
    let (as_python, named) = replayed_or_named::<ElasticEmail>(&fixture, &NAMED).await;
    assert_eq!((as_python, named), (58, 12));
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_python_did_not_do() {
    let fixture = Fixture::read(FIXTURE);
    refuses::<ElasticEmail>(&fixture, "a_text_message", &RESULT).await;
    refuses::<ElasticEmail>(&fixture, "a_text_message", &MEASURES).await;
    refuses::<ElasticEmail>(&fixture, "an_endpoint_over_http_elsewhere", &UNBUILT).await;
}
