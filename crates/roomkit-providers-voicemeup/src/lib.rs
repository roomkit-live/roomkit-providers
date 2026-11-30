//! The VoiceMeUp SMS provider of `RoomKit` Providers.
//!
//! - [`VoiceMeUpSms`]: Python's `VoiceMeUpSMSProvider`. It sends a room's
//!   message to a phone number through VoiceMeUp's `queue_sms` API, a text
//!   longer than a part cut into parts sent one after the other, or a
//!   picture with its caption, from the configuration's number unless the
//!   send names another, and answers with the result Python's gives: the
//!   message's hash, or why it was not sent.
//! - [`VoiceMeUpConfig`]: what the provider is configured with, the
//!   `VoiceMeUpConfig` of `RoomKit`'s Python implementation: the same names,
//!   the same defaults and the same JSON form.
//!
//! The provider is held to the cases captured on `RoomKit`'s Python
//! provider, in `tests/fixtures`: what it sends of a message and what it
//! gives (`python_voicemeup_sms_cases.json`), and what its webhook readers
//! make of a payload (`python_voicemeup_sms_inbound_cases.json`).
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
mod wrap;

pub use config::VoiceMeUpConfig;
pub use provider::VoiceMeUpSms;
