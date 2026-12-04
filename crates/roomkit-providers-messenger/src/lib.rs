//! The Facebook Messenger provider of `RoomKit` Providers.
//!
//! - [`FacebookMessenger`]: Python's `FacebookMessengerProvider`. It sends a
//!   room's message to a Messenger user through the Messenger Platform's
//!   Send API, a text or a media's attachment (its caption the text after
//!   it, a composite part by part), and answers with the result Python's
//!   gives: the first message's id, or why it was not sent, the Graph API's
//!   error as Python reads it. It checks the signature Facebook puts on a
//!   webhook.
//! - [`MessengerConfig`]: what the provider is configured with, the
//!   `MessengerConfig` of `RoomKit`'s Python implementation: the same names,
//!   the same defaults and the same JSON form.
//! - [`parse_messenger_webhook`]: the messages a webhook of Facebook's
//!   brings, as Python's function of the same name reads them.
//!
//! The provider is held to three tables of cases captured on `RoomKit`'s
//! Python provider, in `tests/fixtures`: what it sends of a message and
//! what it gives (`python_messenger_cases.json`), what its signature check
//! decides (`python_messenger_signature_cases.json`), and what the webhook
//! reader makes of a payload (`python_messenger_inbound_cases.json`).
//!
//! It is built on `roomkit-providers-client`, the HTTP client every
//! provider of this repository shares, and on `RoomKit`'s Rust core for
//! the Messenger provider interface, the event a room delivers and the
//! result a send answers. It needs no Python.

#![forbid(unsafe_code)]

mod config;
mod message;
mod provider;
#[cfg(test)]
mod replay;
mod signature;
#[cfg(test)]
mod tests;
mod webhook;

pub use config::MessengerConfig;
pub use provider::FacebookMessenger;
pub use webhook::parse_messenger_webhook;

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
