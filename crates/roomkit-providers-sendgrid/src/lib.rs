//! The SendGrid email provider of `RoomKit` Providers.
//!
//! - [`SendGrid`]: Python's `SendGridProvider`. It sends a room's message
//!   to a recipient through SendGrid's v3 Mail Send API, as plain text or
//!   HTML, and answers with the result Python's gives: the message id
//!   SendGrid names, or why the message was not sent.
//! - [`SendGridConfig`]: what the provider is configured with, the
//!   `SendGridConfig` of `RoomKit`'s Python implementation: the same names,
//!   the same defaults and the same JSON form.
//!
//! The provider is held to a table of cases captured on `RoomKit`'s Python
//! provider (`tests/fixtures/python_sendgrid_email_cases.json`), each with
//! the message, the HTTP exchange and what Python returned.
//!
//! It is built on `roomkit-providers-client`, the HTTP client every
//! provider of this repository shares, and on `RoomKit`'s Rust core for
//! the event a room delivers and the result a send answers. It needs no
//! Python.

#![forbid(unsafe_code)]

mod config;
mod provider;
#[cfg(test)]
mod replay;
#[cfg(test)]
mod tests;

pub use config::SendGridConfig;
pub use provider::SendGrid;

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
