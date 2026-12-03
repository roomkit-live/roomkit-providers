//! The provider and the relay source held to the cases captured on
//! RoomKit's Python `BuzzProvider` and `BuzzRelaySource`
//! (`tests/fixtures/python_buzz_cases.json` and
//! `python_buzz_inbound_cases.json`, written by
//! `scripts/generate_buzz_cases.py`): the same requests posted and the same
//! result given by each method; the same frames exchanged with a relay, the
//! same waits, statuses, messages, reactions and owner's commands handed
//! on; the same reading of an event by each reader.
//!
//! A send case that names an environment (`config.environment`) is posted
//! as in that environment: the bridge is built of its variables, every
//! post failing where httpx refuses one of their proxies, and sent through
//! those it takes.

mod inbound;

use std::net::SocketAddr;
use std::sync::Weak;

use roomkit::ChannelError;
use roomkit::providers::buzz::BuzzRelayProvider as _;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{ChannelId, RoomEvent};
use roomkit_providers_client::Client;
use roomkit_providers_client::harness::Replays;
use roomkit_providers_client::harness::buzz::{
    self, Buzzes, RESULT, SIGNED, Sent, Verifies, refuses, replayed_or_named,
};
use roomkit_providers_client::harness::named::{Does, Entry, Instead, Named};
use roomkit_providers_client::harness::self_test::REQUEST;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::bridge::{Bridge, TIMEOUT};
use crate::{Buzz, BuzzConfig, BuzzRelay};

const FIXTURE: &str = include_str!("../tests/fixtures/python_buzz_cases.json");

/// The relay channel every case reads.
pub(crate) const RELAY_CHANNEL: &str = "6f1c2b9e-4d3a-4f5b-8c7d-0e1f2a3b4c5d";

/// The checks of a signed event and of a body's hash, as the crate makes
/// them.
pub(crate) struct Checked;

impl Verifies for Checked {
    fn verifies(event: &Value) -> bool {
        crate::events::verifies(event)
    }

    fn sha256(bytes: &[u8]) -> String {
        crate::events::hex(&Sha256::digest(bytes))
    }
}

/// The provider of a case, over a relay source built from its
/// configuration, never started: the bridge does not need the
/// WebSocket, which the source's own cases replay.
struct ReplayedBuzz {
    relay: BuzzRelay,
    /// Whether the source's client is taken away, as the capture takes it
    /// (`no client`): a provider over a source that is gone.
    no_client: bool,
    /// Whether the bridge was built in the case's environment, and posts:
    /// it is aimed at the fake through the environment's proxies.
    proxied: bool,
    /// The bridge the source was built with, where the case's environment
    /// fails each post: the one the replay points and paces, which no post
    /// reaches.
    stand_in: Option<Bridge>,
}

impl ReplayedBuzz {
    fn provider(&self) -> Buzz {
        if self.no_client {
            return Buzz::over(Weak::new());
        }
        Buzz::new(&self.relay)
    }

    /// The bridge the replay points and paces.
    fn bridge(&mut self) -> &mut Bridge {
        match &mut self.stand_in {
            Some(bridge) => bridge,
            None => &mut self.relay.agent_mut().bridge,
        }
    }
}

impl Replays for ReplayedBuzz {
    const KEY_HEADER: &'static str = "authorization";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let channel = ChannelId::new("buzz").expect("a channel id");
        let read = BuzzConfig::read(config);
        let (url, key) = (read.relay_url.clone(), read.private_key.clone());
        let mut relay = BuzzRelay::new(read, channel, RELAY_CHANNEL)?;
        let (mut proxied, mut stand_in) = (false, None);
        if let Some(variables) = environment_of(config) {
            let built = Bridge::reading_for_in(variables, &url, &key, TIMEOUT);
            proxied = built.posts();
            let replaced = std::mem::replace(&mut relay.agent_mut().bridge, built);
            stand_in = (!proxied).then_some(replaced);
        }
        Ok(Self {
            relay,
            no_client: config["source"] == "no client",
            proxied,
            stand_in,
        })
    }

    fn client(&mut self) -> &mut Client {
        self.bridge().client_mut()
    }

    fn point_at(&mut self, fake: SocketAddr) {
        if self.proxied {
            self.bridge().aim_at(fake);
        } else {
            self.bridge().point_at(fake);
        }
    }
}

impl Verifies for ReplayedBuzz {
    fn verifies(event: &Value) -> bool {
        Checked::verifies(event)
    }

    fn sha256(bytes: &[u8]) -> String {
        Checked::sha256(bytes)
    }
}

/// The variables of the environment a case's call is made in, where its
/// configuration names one.
fn environment_of(config: &Value) -> Option<Vec<(String, String)>> {
    let named = config.get("environment")?.as_object()?;
    let variable = |(name, value): (&String, &Value)| {
        let value = value.as_str().expect("a variable's value is a text");
        (name.clone(), value.to_owned())
    };
    Some(named.iter().map(variable).collect())
}

/// A `ChannelError` as the error a replay compares.
fn provider_error(error: ChannelError) -> ProviderError {
    match error.downcast::<ProviderError>() {
        Ok(error) => *error,
        Err(other) => ProviderError::new(other.to_string(), ProviderErrorOptions::default()),
    }
}

impl Buzzes for ReplayedBuzz {
    fn sent<'a>(&'a self, event: &'a RoomEvent, to: &'a str) -> Sent<'a> {
        Box::pin(async move {
            self.provider()
                .send(event, to)
                .await
                .map_err(provider_error)
        })
    }

    fn reacted<'a>(&'a self, target_event_id: &'a str, emoji: &'a str) -> Sent<'a> {
        Box::pin(async move {
            let provider = self.provider();
            let sent = provider.send_reaction(target_event_id, emoji).await;
            sent.map_err(provider_error)
        })
    }

    fn unreacted<'a>(&'a self, reaction_event_id: &'a str) -> Sent<'a> {
        Box::pin(async move {
            let provider = self.provider();
            let sent = provider.remove_reaction(reaction_event_id).await;
            sent.map_err(provider_error)
        })
    }
}

/// Why a refused connection is replayed as one lost.
const REFUSED_AS_LOST: &str = "The fake serves a connection refused as one lost once the request \
                               was read (the harness's rule, every provider's): the provider \
                               then says httpx's words of a lost connection, which it says of a \
                               refusal too where nothing listens (All connection attempts \
                               failed), held by the bridge's own test.";

/// Why an IPv6 range in `NO_PROXY` is no refusal.
const IPV6_RANGE_READ: &str = "httpx 0.29 writes an IPv6 range of NO_PROXY (fd00::/8) as \
                               all://[fd00::/8], whose port it does not read, and fails the \
                               client: each post fails, in its words (Invalid port). The HTTP \
                               client reads the range as one, and the bridge posts, here through \
                               the case's proxy, where nothing listens.";

const BY_ITS_OWN_RULE: [Entry; 3] = [
    (
        "a_proxy_and_an_ipv6_range_in_no_proxy",
        IPV6_RANGE_READ,
        &["the result"],
        Instead {
            requests: 0,
            does: Does::Delivers(false, Some("All connection attempts failed")),
        },
    ),
    (
        "a_connection_refused",
        REFUSED_AS_LOST,
        &["the result"],
        Instead {
            requests: 1,
            does: Does::Delivers(
                false,
                Some("Server disconnected without sending a response."),
            ),
        },
    ),
    (
        "a_reaction_and_its_connection_refused",
        REFUSED_AS_LOST,
        &["the result"],
        Instead {
            requests: 1,
            does: Does::Delivers(
                false,
                Some("Server disconnected without sending a response."),
            ),
        },
    ),
];

/// The cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[],
    only_python: &[],
    by_its_own_rule: &BY_ITS_OWN_RULE,
};

#[tokio::test]
async fn every_call_replays_as_python() {
    let fixture = buzz::read(FIXTURE);
    NAMED.set_apart(&fixture);
    let (as_python, named) = replayed_or_named::<ReplayedBuzz>(&fixture, &NAMED).await;
    assert_eq!((as_python, named), (81, 3));
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_is_not_python_s() {
    let fixture = buzz::read(FIXTURE);
    refuses::<ReplayedBuzz>(&fixture, "a_text", &RESULT).await;
    // buzzkit's connect timeout is its read timeout: a connect timeout
    // made the read one is no wrong here.
    let request: Vec<_> = REQUEST
        .into_iter()
        .filter(|(what, _, _)| *what != "another connect timeout")
        .collect();
    refuses::<ReplayedBuzz>(&fixture, "a_text", &request).await;
    refuses::<ReplayedBuzz>(&fixture, "a_text", &SIGNED).await;
}
