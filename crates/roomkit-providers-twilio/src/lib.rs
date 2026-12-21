//! The Twilio SMS, `WhatsApp` and RCS providers of `RoomKit` Providers.
//!
//! - [`TwilioSms`]: Python's `TwilioSMSProvider`. It sends a room's message
//!   to a phone number through Twilio's Messages API, its text and up to
//!   ten pictures, from the configuration's number or through its
//!   messaging service, and answers with the result Python's gives: the
//!   message's sid, or why it was not sent. It checks the signature Twilio
//!   puts on a webhook ([`TwilioSms::verify_signature`]).
//! - [`TwilioConfig`]: what the provider is configured with, the
//!   `TwilioConfig` of `RoomKit`'s Python implementation: the same names,
//!   the same defaults and the same JSON form.
//! - [`parse_twilio_webhook`] and [`extract_twilio_meta`]: the message a
//!   webhook of Twilio's brings, and what it says, normalized as
//!   `RoomKit`'s `WebhookMeta`, as Python's functions of the same names
//!   read them.
//! - [`TwilioRcs`] and [`TwilioRcsConfig`]: Python's `TwilioRCSProvider`
//!   and `TwilioRCSConfig`. It sends a room's message over RCS through an
//!   RCS-enabled messaging service, falling back to SMS unless the send
//!   says not to, on the same Messages API; [`parse_twilio_rcs_webhook`]
//!   reads the message an RCS webhook brings.
//!
//! Each provider is held to three tables of cases captured on `RoomKit`'s
//! Python provider, in `tests/fixtures`: what it sends of a message and
//! what it gives (`python_twilio_sms_cases.json`,
//! `python_twilio_rcs_cases.json`), what its signature check decides
//! (`python_twilio_sms_signature_cases.json`,
//! `python_twilio_rcs_signature_cases.json`), and what the webhook readers
//! make of a payload (`python_twilio_sms_inbound_cases.json`,
//! `python_twilio_rcs_inbound_cases.json`).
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
#[cfg(test)]
mod replay;
mod signature;
#[cfg(test)]
mod tests;
mod webhook;
mod whatsapp;

pub use config::TwilioConfig;
pub use provider::{TwilioSms, TwilioVerifyOptions};
pub use rcs::TwilioRcs;
pub use rcs_config::TwilioRcsConfig;
/// `WhatsApp` uses the same inbound form and signature as Twilio SMS.
pub use webhook::parse_twilio_webhook as parse_twilio_whatsapp_webhook;
pub use webhook::{extract_twilio_meta, parse_twilio_rcs_webhook, parse_twilio_webhook};
pub use whatsapp::TwilioWhatsApp;

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
