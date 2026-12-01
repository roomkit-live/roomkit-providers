//! The Sinch SMS provider of `RoomKit` Providers.
//!
//! - [`SinchSms`]: Python's `SinchSMSProvider`. It sends a room's message
//!   to a phone number through Sinch's XMS batches API, its text, or its
//!   pictures with their caption as an MMS, from the configuration's number
//!   unless the send names another, and answers with the result Python's
//!   gives: the batch's id, or why it was not sent. It checks the signature
//!   Sinch puts on a webhook (its
//!   [`SmsProvider::verify_signature`](roomkit::providers::sms::SmsProvider::verify_signature)).
//! - [`SinchConfig`]: what the provider is configured with, the
//!   `SinchConfig` of `RoomKit`'s Python implementation: the same names, the
//!   same defaults and the same JSON form.
//! - [`parse_sinch_webhook`] and [`extract_sinch_meta`]: the message a
//!   webhook of Sinch's brings, and what it says, normalized as `RoomKit`'s
//!   `WebhookMeta`, as Python's functions of the same names read them.
//!
//! The provider is held to three tables of cases captured on `RoomKit`'s
//! Python provider, in `tests/fixtures`: what it sends of a message and
//! what it gives (`python_sinch_sms_cases.json`), what its signature check
//! decides (`python_sinch_sms_signature_cases.json`), and what the webhook
//! readers make of a payload (`python_sinch_sms_inbound_cases.json`).
//!
//! It is built on `roomkit-providers-client`, the HTTP client every
//! provider of this repository shares, and on `RoomKit`'s Rust core for
//! the SMS provider interface, the event a room delivers and the result a
//! send answers. It needs no Python.

#![forbid(unsafe_code)]

mod config;
mod provider;
#[cfg(test)]
mod replay;
#[cfg(test)]
mod tests;
mod webhook;

pub use config::{SinchConfig, SinchRegion};
pub use provider::SinchSms;
pub use webhook::{extract_sinch_meta, parse_sinch_webhook};

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
