//! The Telegram provider of `RoomKit` Providers.
//!
//! - [`TelegramBot`]: Python's `TelegramBotProvider`. It sends a room's
//!   message to a Telegram chat through the Bot API, its Markdown rendered
//!   as Telegram shows it (bold, links, code, quotes, tables as monospace
//!   blocks), split under Telegram's limit, each long code block sent as a
//!   document, or first as Bot API 10.1 Rich Messages where its
//!   configuration asks for `rich_messages`; a rich message's buttons as an
//!   inline keyboard; a media, a location, a video or an audio by its own
//!   method; a composite part by part, in order. It checks the secret token
//!   Telegram puts on a webhook.
//! - [`TelegramBotApi`]: Python's `TelegramBotAPI`, the Bot API's other
//!   methods (the bot's identity, the webhook, typing, button answers,
//!   edits, files), each answering with a `ProviderResult` read alike;
//!   [`TelegramBot`] derefs to it.
//! - [`TelegramConfig`]: what the provider is configured with, Python's
//!   `TelegramConfig`: the same names, the same defaults and the same JSON
//!   form.
//! - The readers of what a webhook brings: [`parse_telegram_webhook`],
//!   [`parse_telegram_message`], [`parse_telegram_update`],
//!   [`parse_telegram_callback`], [`entity_text`] and [`mentions_bot`], as
//!   Python's functions of the same names read it.
//!
//! The provider is held to tables of cases captured on `RoomKit`'s Python
//! provider, in `tests/fixtures`, and its rendering to cases captured on
//! telegramify-markdown 1.4.4, the formatter Python's renders with (MIT,
//! Copyright (c) 2024 Jasmine; its notice is
//! `LICENSE-telegramify-markdown`), ported here on pulldown-cmark, the
//! parser it is built on.
//!
//! It is built on `roomkit-providers-client`, the HTTP client every
//! provider of this repository shares, and on `RoomKit`'s Rust core for
//! the Telegram provider interface, the event a room delivers and the
//! result a send answers. It needs no Python.

#![forbid(unsafe_code)]

mod api;
mod bot;
mod config;
mod inbound;
mod mime;
mod render;
#[cfg(test)]
mod render_replay;
#[cfg(test)]
mod replay;
#[cfg(test)]
mod tests;
mod upload;

pub use api::{EditMessageTextOptions, GetUpdatesOptions, SetWebhookOptions, TelegramBotApi};
pub use bot::TelegramBot;
pub use config::TelegramConfig;
pub use inbound::{
    TelegramCallback, TelegramMessageParts, TelegramUpdate, entity_text, mentions_bot,
    parse_telegram_callback, parse_telegram_message, parse_telegram_update, parse_telegram_webhook,
};

/// The README's example, compiled with the crate's documentation tests:
/// what it says of the crate's names stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
