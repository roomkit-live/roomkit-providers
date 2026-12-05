//! The Microsoft Teams provider of `RoomKit` Providers.
//!
//! - [`BotFrameworkTeams`]: Python's `BotFrameworkTeamsProvider`, the core's
//!   `TeamsProvider`. It checks the token on a Bot Framework request
//!   (`verify_signature`) as botbuilder's adapter does, against the keys
//!   Microsoft publishes, kept a day; keeps the reference of the
//!   conversation an activity came from (`save_conversation_reference`);
//!   sends a room's message to a conversation it keeps, a thread's reply
//!   among them; starts a personal or a channel conversation; and reads the
//!   roster of an activity's conversation (`get_member`, `list_members`).
//!   It calls the connector with the bot's token, which roomkit-auth's
//!   `MicrosoftEntra` asks of Microsoft Entra as MSAL asks it.
//! - [`TeamsConfig`]: what the provider is configured with, Python's
//!   `TeamsConfig`: the bot's app id, a client secret or a certificate, the
//!   tenant.
//! - [`ConversationReferenceStore`] and
//!   [`InMemoryConversationReferenceStore`]: where the provider keeps its
//!   conversations, Python's store and its in-memory one.
//! - [`parse_teams_webhook`], [`parse_teams_activity`], [`is_bot_added`]
//!   and [`parse_teams_reactions`]: what a Bot Framework activity brings,
//!   as Python's functions of the same names read it.
//!
//! Each is held to a table of cases captured on `RoomKit`'s Python
//! provider, in `tests/fixtures`: what each reader makes of an activity
//! (`python_teams_inbound_cases.json`), what the check decides of a
//! request and which documents it fetches
//! (`python_teams_signature_cases.json`), what the configuration keeps or
//! refuses (`python_teams_config_cases.json`), and what each call that
//! reaches Microsoft asks, waits and gives, and what it keeps
//! (`python_teams_cases.json`).
//!
//! It is built on `RoomKit`'s Rust core for the message an activity
//! brings. It needs no Python.

#![forbid(unsafe_code)]

mod auth;
mod bot_token;
#[cfg(test)]
mod calls_replay;
mod change;
mod config;
mod connector;
mod create;
mod member;
mod provider;
mod python;
mod reference;
#[cfg(test)]
mod replay;
mod roster;
mod send;
mod store;
#[cfg(test)]
mod tests;
mod webhook;

pub use config::TeamsConfig;
pub use create::CreateConversationOptions;
pub use member::TeamsMember;
pub use provider::{BotFrameworkTeams, BotFrameworkTeamsOptions};
pub use roster::ListMembersOptions;
pub use store::{
    ConversationReferenceStore, InMemoryConversationReferenceStore, Reference,
    SaveWithUserInfoOptions, StoreFuture,
};
pub use webhook::{is_bot_added, parse_teams_activity, parse_teams_reactions, parse_teams_webhook};

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
