//! The webhook provider held to the cases captured on RoomKit's Python
//! `WebhookHTTPProvider` (`tests/fixtures/python_webhook_cases.json` and
//! `python_webhook_inbound_cases.json`, written by
//! `scripts/generate_webhook_cases.py`): the same request sent, the same
//! signature, the same result given, the same message read of a payload.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};

use roomkit::providers::http::HttpProvider;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::RoomEvent;
use roomkit_providers_client::Client;
use roomkit_providers_client::harness::named::{Does, Entry, Instead, Named};
use roomkit_providers_client::harness::self_test::REQUEST;
use roomkit_providers_client::harness::sms::webhook::{self, Check, Checks, READ_FAILURE, parsed};
use roomkit_providers_client::harness::webhook::{
    Delivers, MEASURES, RESULT, Sent, UNBUILT, refuses, replayed_or_named,
};
use roomkit_providers_client::harness::{Fixture, Replays};
use serde_json::{Value, json};

use crate::{HttpProviderConfig, RoomKitEnvelope, WebhookHttp, parse_http_webhook};

const FIXTURE: &str = include_str!("../tests/fixtures/python_webhook_cases.json");
const INBOUND: &str = include_str!("../tests/fixtures/python_webhook_inbound_cases.json");

/// What the capture's resolver gave each name: the fixture's
/// `notes.answers`, none for a name with no answer.
fn answers() -> BTreeMap<String, Option<Vec<IpAddr>>> {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    serde_json::from_value(fixture["notes"]["answers"].clone()).unwrap()
}

/// The capture's resolver: the addresses the table gives `host`.
fn resolve(host: &str, _port: u16) -> Vec<IpAddr> {
    answers().remove(host).flatten().unwrap_or_default()
}

impl Replays for WebhookHttp {
    /// The header a provider built without a secret does not send.
    const KEY_HEADER: &'static str = "x-roomkit-signature";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let config = HttpProviderConfig::read_resolved_by(config, resolve)
            .map_err(|refused| ProviderError::new(refused, ProviderErrorOptions::default()))?;
        Self::with_shape_resolved_by(config, RoomKitEnvelope, resolve)
    }

    fn client(&mut self) -> &mut Client {
        &mut self.client
    }

    fn point_at(&mut self, fake: SocketAddr) {
        Self::point_at(self, fake);
    }
}

impl Delivers for WebhookHttp {
    const KEY: &'static str = "secret";

    fn delivered<'a>(&'a self, event: &'a RoomEvent, to: &'a str) -> Sent<'a> {
        Box::pin(async move {
            let sent = HttpProvider::send(self, event, to).await;
            sent.map_err(|error| {
                ProviderError::new(error.to_string(), ProviderErrorOptions::default())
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

/// Why an answer that holds `NaN` names no id.
const NOT_JSON: &str = "Python's JSON reader takes NaN, which JSON has no word for, wherever \
     the answer holds it: its result names the message_id ('nan' when the id itself is NaN). \
     The provider reads JSON alone: an answer that holds NaN is no JSON, and names no id; the \
     message is delivered all the same.";

/// A named case of an answer that holds `NaN`: delivered, with no id.
const fn not_json(name: &'static str) -> Entry {
    let does = Does::Delivers(true, None);
    (
        name,
        NOT_JSON,
        &["the result"],
        Instead { requests: 1, does },
    )
}

/// Why a header's value past ASCII is a failed result.
const HEADER_PAST_ASCII: &str = "Python lets httpx2's UnicodeEncodeError out of send for a \
     configured header's value past ASCII, which names the header. The provider refuses the \
     value before any request, as a failed result in its own words.";

/// The send cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[],
    only_python: &[(
        "a_configured_header_beyond_ascii",
        HEADER_PAST_ASCII,
        &["a "],
        Instead {
            requests: 0,
            does: Does::Delivers(false, Some("the x-team header's value cannot be sent")),
        },
    )],
    by_its_own_rule: &[
        lost("refused"),
        lost("lost_midway"),
        not_json("a_message_id_that_is_nan"),
        not_json("nan_elsewhere_in_the_answer"),
    ],
};

#[tokio::test]
async fn every_send_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    NAMED.set_apart(&fixture);
    let (as_python, named) = replayed_or_named::<WebhookHttp>(&fixture, &NAMED).await;
    assert_eq!((as_python, named), (67, 5));
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_python_did_not_do() {
    let fixture = Fixture::read(FIXTURE);
    refuses::<WebhookHttp>(&fixture, "a_secret_signs_the_body", &RESULT).await;
    refuses::<WebhookHttp>(&fixture, "a_secret_signs_the_body", &MEASURES).await;
    refuses::<WebhookHttp>(&fixture, "a_secret_signs_the_body", &REQUEST).await;
    refuses::<WebhookHttp>(&fixture, "a_name_inside_the_network", &UNBUILT).await;
}

/// What the parser makes of an inbound case's payload.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the webhook replay takes none for a call not ported: every call here is"
)]
fn received(case: &Check) -> Option<Value> {
    let received = case.received();
    let read = parse_http_webhook(&received.payload, &received.channel_id);
    Some(json!({ "parse": parsed(read.map(Some)) }))
}

/// The webhook cases read otherwise than Python: none.
const INBOUND_NAMED: webhook::Named = webhook::Named {
    questioned_otherwise: &[],
    by_its_own_rule: &[],
    not_ported: &[],
};

#[test]
fn every_webhook_is_read_as_python() {
    let checks = Checks::read(INBOUND);
    INBOUND_NAMED.set_apart(&checks);
    let (as_python, named) = webhook::replayed_or_named(&checks, &INBOUND_NAMED, received);
    assert_eq!((as_python, named), (18, 0));
}

// The replay compares what it says it compares: each wrong refused.
#[test]
fn the_webhook_replay_refuses_what_python_did_not_do() {
    let inbound = Checks::read(INBOUND);
    webhook::refuses(
        &inbound,
        "a_body_that_is_a_number",
        received,
        &READ_FAILURE[..1],
    );
}
