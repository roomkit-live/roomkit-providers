//! The Microsoft Teams provider of `RoomKit` Providers.
//!
//! - [`parse_teams_webhook`], [`parse_teams_activity`], [`is_bot_added`]
//!   and [`parse_teams_reactions`]: what a Bot Framework activity brings,
//!   as Python's functions of the same names read it.
//!
//! The readers are held to a table of cases captured on `RoomKit`'s
//! Python provider, in `tests/fixtures`: what each makes of an activity
//! (`python_teams_inbound_cases.json`).
//!
//! It is built on `RoomKit`'s Rust core for the message an activity
//! brings. It needs no Python.

#![forbid(unsafe_code)]

mod auth;
mod config;
mod provider;
mod python;
#[cfg(test)]
mod replay;
mod webhook;

pub use config::TeamsConfig;
pub use provider::BotFrameworkTeams;
pub use webhook::{is_bot_added, parse_teams_activity, parse_teams_reactions, parse_teams_webhook};
