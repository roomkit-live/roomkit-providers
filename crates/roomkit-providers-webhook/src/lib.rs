//! The generic HTTP webhook provider of `RoomKit` Providers.
//!
//! - [`WebhookHttp`]: Python's `WebhookHTTPProvider`. It posts a room's
//!   message as JSON to the URL it is configured with, signed with
//!   HMAC-SHA256 when a secret is set, and answers with the result Python's
//!   gives: the message's id the webhook names, or why it was not sent, in
//!   the words of Python's `handle_http_error`.
//! - [`WebhookShape`]: what the provider sends of an event, Python's
//!   `build_payload` and `build_headers`, which a subclass overrides there;
//!   [`RoomKitEnvelope`] is RoomKit's own.
//! - [`HttpProviderConfig`]: what the provider is configured with, the
//!   `HTTPProviderConfig` of `RoomKit`'s Python implementation: the same
//!   names, the same defaults, the same JSON form, and the same check of
//!   the URL, which must name a public destination.
//! - [`parse_http_webhook`]: the message a caller posts to an application's
//!   endpoint, as Python's function of the same name reads it.
//!
//! The provider is held to two tables of cases captured on `RoomKit`'s
//! Python provider, in `tests/fixtures`: what it sends of a message and
//! what it gives (`python_webhook_cases.json`), and what the reader makes
//! of a payload (`python_webhook_inbound_cases.json`).
//!
//! It is built on `roomkit-providers-client`, the HTTP client every
//! provider of this repository shares, and on `RoomKit`'s Rust core for
//! the webhook provider interface, the event a room delivers and the
//! result a send answers. It needs no Python.

#![forbid(unsafe_code)]

mod answer;
mod config;
mod provider;
#[cfg(test)]
mod replay;
mod shape;
mod webhook;

pub use config::HttpProviderConfig;
pub use provider::WebhookHttp;
pub use shape::{
    RoomKitEnvelope, SIGNATURE_HEADER, WebhookShape, envelope, python_json, signature,
    signed_headers,
};
pub use webhook::parse_http_webhook;

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
