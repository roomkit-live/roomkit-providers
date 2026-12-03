//! The Discord bot provider and gateway of `RoomKit` Providers.
//!
//! - [`DiscordGateway`]: Python's `DiscordGatewaySource`. It connects to
//!   Discord's gateway as the bot, keeps the channels the gateway makes
//!   known, and hands on each message it reads as an [`InboundMessage`]
//!   (Python's `parse_discord_message`) and each reaction added or removed
//!   ([`DiscordReaction`], the dict Python's `on_event` gets), as a stream
//!   ([`DiscordEvents`]) a host hands to the kit. For a host's own parser
//!   (Python's `parser`), it hands each message unparsed instead
//!   ([`DiscordGateway::with_own_parser`]): a [`DiscordMessage`], what
//!   discord.py's `Message` holds of it, which [`parse_discord_message`]
//!   reads as Python's does.
//! - [`DiscordBot`]: Python's `DiscordBotProvider`. It sends a room's event
//!   to a Discord channel and adds a reaction to a message, over Discord's
//!   REST API, beside the gateway it is built over: the core's
//!   `DiscordProvider`, which a Discord channel (`roomkit::discord_channel`)
//!   sends through.
//! - [`DiscordConfig`]: what both are configured with, Python's
//!   `DiscordConfig`: the same names and the same defaults.
//!
//! Both are held to two tables of cases captured on `RoomKit`'s Python
//! provider and source, in `tests/fixtures`: what the bot sends and gives
//! (`python_discord_cases.json`), and what the gateway makes of each
//! dispatch (`python_discord_inbound_cases.json`).
//!
//! The gateway's protocol (identification, heartbeats, resumes,
//! reconnections) is `twilight-gateway`'s; the events it reads are read
//! here, as discord.py reads them. The REST requests are sent on
//! `roomkit-providers-client`, the HTTP client every provider of this
//! repository shares, with discord.py's rate limits and tries. It needs no
//! Python.
//!
//! [`InboundMessage`]: roomkit_core::model::InboundMessage

#![forbid(unsafe_code)]

mod bot;
mod config;
mod gateway;
mod json;
mod message;
mod numbers;
mod payload;
mod ratelimit;
#[cfg(test)]
mod replay;
mod rest;
mod state;
#[cfg(test)]
mod testing;

pub use bot::DiscordBot;
pub use config::DiscordConfig;
pub use gateway::{DiscordEvent, DiscordEvents, DiscordGateway, DiscordLog};
pub use message::{
    DiscordMessage, DiscordReaction, MessageAttachment, MessageAuthor, MessageChannel,
    MessageGuild, MessageReference, ReactionAction, parse_discord_message,
};
pub use state::GatewayStatus;

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
