//! The VoiceMeUp SMS provider of `RoomKit` Providers.
//!
//! - [`VoiceMeUpSms`]: Python's `VoiceMeUpSMSProvider`. It sends a room's
//!   message to a phone number through VoiceMeUp's `queue_sms` API, a text
//!   longer than a part cut into parts sent one after the other, or a
//!   picture with its caption, from the configuration's number unless the
//!   send names another, and answers with the result Python's gives: the
//!   message's hash, or why it was not sent. It reads the message a
//!   webhook brings ([`VoiceMeUpSms::parse_inbound`]), joining the two
//!   webhooks of a split MMS as [`VoiceMeUpSms::configure_mms`] and
//!   [`ConfigureMmsOptions`] say.
//! - [`VoiceMeUpConfig`]: what the provider is configured with, the
//!   `VoiceMeUpConfig` of `RoomKit`'s Python implementation: the same names,
//!   the same defaults and the same JSON form.
//! - [`extract_voicemeup_meta`]: what a webhook says, normalized, as
//!   Python's reads it.
//!
//! The provider is held to the cases captured on `RoomKit`'s Python
//! provider, in `tests/fixtures`: what it sends of a message and what it
//! gives (`python_voicemeup_sms_cases.json`), what its signature check
//! decides (`python_voicemeup_sms_signature_cases.json`: VoiceMeUp signs
//! no webhook), and what its webhook readers make of a payload, the two
//! webhooks of a split MMS one after the other included
//! (`python_voicemeup_sms_inbound_cases.json`).
//!
//! It is built on `roomkit-providers-client`, the HTTP client every
//! provider of this repository shares, and on `RoomKit`'s Rust core for
//! the SMS provider interface, the event a room delivers and the result a
//! send answers. It needs no Python.

#![forbid(unsafe_code)]

mod config;
mod mms;
mod provider;
#[cfg(test)]
mod replay;
#[cfg(test)]
mod tests;
mod webhook;
mod wrap;

pub use config::VoiceMeUpConfig;
pub use mms::{ConfigureMmsOptions, OnMmsTimeout};
#[doc(hidden)]
pub use mms::{TimedOut, Untimed};
pub use provider::VoiceMeUpSms;
pub use webhook::extract_voicemeup_meta;

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
