//! The Buzz provider and relay source of `RoomKit` Providers.
//!
//! Buzz is Block's chat over a Nostr relay.
//!
//! - [`BuzzRelay`]: Python's `BuzzRelaySource`. It connects to the relay
//!   as the agent (NIP-42), joins and reads one of its channels, announces
//!   the agent's presence, and hands on each message it reads as an
//!   [`InboundMessage`], each reaction ([`BuzzReaction`], the dict Python's
//!   `on_event` gets) and each of the owner's commands, as a stream
//!   ([`BuzzEvents`]) a host hands to the kit.
//! - [`Buzz`]: Python's `BuzzProvider`. It posts a room's event to a Buzz
//!   channel, adds a reaction and retracts one, through the relay's HTTP
//!   bridge, as the agent of the source it is built over: the core's
//!   `BuzzRelayProvider`, which a Buzz channel (`roomkit::buzz_channel`)
//!   sends through.
//! - [`BuzzConfig`]: what both are configured with, Python's `BuzzConfig`:
//!   the same names and the same defaults.
//! - The readers of the relay's events, Python's: [`parse_buzz_event`],
//!   [`default_message_parser`], [`parse_buzz_reaction`] and
//!   [`huddle_announcement_parser`].
//!
//! Both are held to two tables of cases captured on `RoomKit`'s Python
//! provider and source, in `tests/fixtures`: what the provider posts and
//! gives (`python_buzz_cases.json`), and what the source exchanges with a
//! relay and hands on, and what the readers make of an event
//! (`python_buzz_inbound_cases.json`).
//!
//! The events are built, signed and verified by Block's `buzz-sdk` and
//! `buzz-core`, as buzzkit builds them. The bridge's requests are sent on
//! `roomkit-providers-client`, the HTTP client every provider of this
//! repository shares; the relay's WebSocket on `tokio-tungstenite`,
//! through a proxy and redirects as Python's websockets reaches it. It
//! needs no Python. A TLS handshake that fails, the relay's or an `https`
//! proxy's, is worded by rustls (`invalid peer certificate: …`), where
//! Python's words are OpenSSL's: the TLS library forces them.
//!
//! [`InboundMessage`]: roomkit_core::model::InboundMessage

#![forbid(unsafe_code)]

mod agent;
mod bridge;
mod config;
mod events;
mod json;
mod owner;
mod provider;
mod readers;
mod relay;
#[cfg(test)]
mod replay;
#[cfg(test)]
mod tests;
mod user_information;

use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_client::Failure;

pub use config::BuzzConfig;
pub use provider::Buzz;
pub use readers::{
    BuzzParser, BuzzReaction, BuzzReadError, KIND_DELETION, KIND_HUDDLE_STARTED, KIND_REACTION,
    KIND_STREAM_MESSAGE, ReactionAction, default_message_parser, huddle_announcement_parser,
    parse_buzz_event, parse_buzz_reaction,
};
#[cfg(feature = "replay")]
pub use relay::BuzzReplay;
pub use relay::{BuzzEvent, BuzzEvents, BuzzLog, BuzzRelay, BuzzTurns, RelayStatus};

/// The label of the crate's errors.
const PROVIDER: &str = "buzz";

/// An error of a source or a configuration that cannot be used, in
/// `said`'s words.
pub(crate) fn refused(said: impl Into<String>) -> ProviderError {
    let options = ProviderErrorOptions {
        provider: PROVIDER.to_owned(),
        before_request: true,
        ..ProviderErrorOptions::default()
    };
    ProviderError::new(said.into(), options)
}

/// The error of a provider whose HTTP client could not be built.
pub(crate) fn unbuilt(failure: &Failure) -> ProviderError {
    roomkit_providers_client::Exit::unbuilt(PROVIDER, failure)
}

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
