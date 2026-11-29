//! The Elastic Email provider of `RoomKit` Providers.
//!
//! - [`ElasticEmail`]: Python's `ElasticEmailProvider`. It sends a room's
//!   message to a recipient through Elastic Email's v2 API, as plain text
//!   or HTML, and answers with the result Python's gives: the transaction
//!   id Elastic Email names, or why the message was not sent.
//! - [`ElasticEmailConfig`]: what the provider is configured with, the
//!   `ElasticEmailConfig` of `RoomKit`'s Python implementation: the same
//!   names, the same defaults and the same JSON form.
//!
//! The v2 API takes the key in the form a request sends, where a proxy or
//! a server's log may keep it: Python's provider sends it so, and so does
//! this one.
//!
//! The provider is held to a table of cases captured on `RoomKit`'s Python
//! provider (`tests/fixtures/python_elasticemail_email_cases.json`), each
//! with the message, the HTTP exchange and what Python returned.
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

pub use config::ElasticEmailConfig;
pub use provider::ElasticEmail;

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
