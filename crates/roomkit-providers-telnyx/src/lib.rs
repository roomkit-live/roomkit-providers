//! The Telnyx SMS and RCS providers of `RoomKit` Providers.
//!
//! - [`TelnyxSms`]: Python's `TelnyxSMSProvider`. It sends a room's message
//!   to a phone number through Telnyx's Messages API, its text and its
//!   pictures, from the configuration's number unless the send names
//!   another, through the configuration's messaging profile when it names
//!   one, and answers with the result Python's gives: the message's id, or
//!   why it was not sent. It checks the Ed25519 signature Telnyx puts on a
//!   webhook, and that its timestamp is recent
//!   ([`TelnyxSms::verify_signature`]).
//! - [`TelnyxConfig`]: what the provider is configured with, the
//!   `TelnyxConfig` of `RoomKit`'s Python implementation: the same names,
//!   the same defaults and the same JSON form.
//! - [`parse_telnyx_webhook`] and [`extract_telnyx_meta`]: the message a
//!   webhook of Telnyx's brings, and what it says, normalized as `RoomKit`'s
//!   `WebhookMeta`, as Python's functions of the same names read them.
//! - [`TelnyxRcs`] and [`TelnyxRcsConfig`]: Python's `TelnyxRCSProvider` and
//!   `TelnyxRCSConfig`. It sends a room's message over RCS as the
//!   configuration's agent, falling back to SMS unless the send says not
//!   to, says whether a number takes RCS
//!   ([`check_capability`](roomkit::providers::rcs::RcsProvider::check_capability)),
//!   and checks a webhook's signature as the SMS provider does;
//!   [`parse_telnyx_rcs_webhook`] reads the message an RCS webhook brings.
//!
//! Each provider is held to three tables of cases captured on `RoomKit`'s
//! Python provider, in `tests/fixtures`: what it sends of a message and
//! what it gives (`python_telnyx_sms_cases.json`,
//! `python_telnyx_rcs_cases.json`, which also holds the checks of a
//! number), what its signature check decides
//! (`python_telnyx_sms_signature_cases.json`,
//! `python_telnyx_rcs_signature_cases.json`), and what the webhook readers
//! make of a payload (`python_telnyx_sms_inbound_cases.json`,
//! `python_telnyx_rcs_inbound_cases.json`).
//!
//! It is built on `roomkit-providers-client`, the HTTP client every
//! provider of this repository shares, and on `RoomKit`'s Rust core for
//! the SMS provider interface, the event a room delivers and the result a
//! send answers. It needs no Python.

#![forbid(unsafe_code)]

mod config;
mod provider;
mod rcs;
mod rcs_config;
#[cfg(test)]
mod rcs_tests;
mod rcs_webhook;
#[cfg(test)]
mod replay;
mod signature;
#[cfg(test)]
mod tests;
mod webhook;

pub use config::TelnyxConfig;
pub use provider::{TelnyxSms, TelnyxSmsOptions, TelnyxVerifyOptions};
pub use rcs::{TelnyxRcs, TelnyxRcsOptions};
pub use rcs_config::TelnyxRcsConfig;
pub use rcs_webhook::parse_telnyx_rcs_webhook;
pub use webhook::{ParseTelnyxWebhookOptions, extract_telnyx_meta, parse_telnyx_webhook};

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
