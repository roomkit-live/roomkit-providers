//! The Microsoft Teams provider of `RoomKit` Providers.
//!
//! - [`BotFrameworkTeams`]: Python's `BotFrameworkTeamsProvider`. It checks
//!   the token on a Bot Framework request (`verify_signature`) as
//!   botbuilder's adapter does, against the keys Microsoft publishes, kept
//!   a day. Sending a room's message is still to come.
//! - [`TeamsConfig`]: what the provider is configured with, Python's
//!   `TeamsConfig`: the bot's app id, a client secret or a certificate, the
//!   tenant.
//! - [`parse_teams_webhook`], [`parse_teams_activity`], [`is_bot_added`]
//!   and [`parse_teams_reactions`]: what a Bot Framework activity brings,
//!   as Python's functions of the same names read it.
//!
//! Each is held to a table of cases captured on `RoomKit`'s Python
//! provider, in `tests/fixtures`: what each reader makes of an activity
//! (`python_teams_inbound_cases.json`), what the check decides of a
//! request and which documents it fetches
//! (`python_teams_signature_cases.json`), what the configuration keeps or
//! refuses (`python_teams_config_cases.json`).
//!
//! It is built on `RoomKit`'s Rust core for the message an activity
//! brings. It needs no Python.

#![forbid(unsafe_code)]

mod auth;
#[cfg(test)]
mod calls_replay;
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
