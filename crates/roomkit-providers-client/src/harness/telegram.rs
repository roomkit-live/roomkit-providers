//! The replay of a Telegram provider's cases (RFC Appendix A.13): what a
//! case asks of the provider, a room's send or one of the Bot API's other
//! methods, replayed as every delivery provider's is (the harness's own
//! `delivery` module). Its secret-token check and its webhook parser are
//! replayed as an SMS provider's are ([`sms::webhook`](super::sms::webhook)).
//!
//! A case's request names its method (`method`) and holds its arguments:
//! for a send, the content of the event the room delivers and the
//! recipient. What Python gave is the method's return value as JSON.

use std::future::Future;
use std::pin::Pin;

use roomkit_ai::ProviderError;
use roomkit_core::model::{EventContent, RoomEvent};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::delivery::{self, Given, Kind};
pub use super::delivery::{MEASURES, RESULT, UNBUILT};
use super::fake::Door;
use super::named::Named;
use super::self_test::Wrong;
use super::{Case, Fixture, Replayed, Replays};

/// The call of every Telegram case: the method its request names.
pub const TELEGRAM_CALL: &str = "telegram_call";

/// A future of what a provider's method gave, as JSON.
pub type Called<'a> = Pin<Box<dyn Future<Output = Result<Value, ProviderError>> + Send + 'a>>;

/// What a case asks of a Telegram provider: the method and its arguments,
/// as Python's are named.
#[derive(Debug, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Asked {
    /// `send(event, to)`, the event an agent's message of `content`.
    Send {
        /// The content of the event the room delivers.
        content: EventContent,
        /// The chat.
        to: String,
        /// Whether the event is sent twice, as a delivery's retry sends
        /// it again: the second's result is the one written.
        #[serde(default)]
        twice: bool,
    },
    /// `get_me()`.
    GetMe {},
    /// `get_updates(limit=..., offset=...)`.
    GetUpdates {
        /// The most updates to take.
        limit: i64,
        /// The first update to take.
        offset: Option<i64>,
    },
    /// `set_webhook(url, secret=..., allowed_updates=...,
    /// drop_pending_updates=...)`, then, where `then_verify` holds a
    /// header's value, `verify_signature(b"{}", then_verify)`.
    SetWebhook {
        /// The webhook's URL.
        url: String,
        /// The secret, the configuration's when `None`.
        secret: Option<String>,
        /// The update kinds.
        allowed_updates: Option<Vec<String>>,
        /// Whether pending updates are dropped.
        drop_pending_updates: bool,
        /// The secret token a webhook then carries.
        then_verify: Option<String>,
    },
    /// `delete_webhook(drop_pending_updates=...)`.
    DeleteWebhook {
        /// Whether pending updates are dropped.
        drop_pending_updates: bool,
    },
    /// `leave_chat(chat_id)`.
    LeaveChat {
        /// The chat.
        chat_id: String,
    },
    /// `send_message(chat_id, text)`.
    SendMessage {
        /// The chat.
        chat_id: String,
        /// The text.
        text: String,
    },
    /// `send_force_reply(chat_id, text)`.
    SendForceReply {
        /// The chat.
        chat_id: String,
        /// The text.
        text: String,
    },
    /// `send_chat_action(chat_id, action)`.
    SendChatAction {
        /// The chat.
        chat_id: String,
        /// The action.
        action: String,
    },
    /// `answer_callback_query(callback_query_id, text)`.
    AnswerCallbackQuery {
        /// The query.
        callback_query_id: String,
        /// The toast.
        text: String,
    },
    /// `edit_message_text(chat_id, message_id, text, reply_markup=...)`.
    EditMessageText {
        /// The chat.
        chat_id: String,
        /// The message, an integer or a text.
        message_id: Value,
        /// The new text.
        text: String,
        /// The new keyboard.
        reply_markup: Option<Map<String, Value>>,
    },
    /// `edit_message_reply_markup(chat_id, message_id, reply_markup)`.
    EditMessageReplyMarkup {
        /// The chat.
        chat_id: String,
        /// The message.
        message_id: Value,
        /// The new keyboard.
        reply_markup: Map<String, Value>,
    },
    /// `get_file(file_id)`: the path, or `null`.
    GetFile {
        /// The file.
        file_id: String,
    },
    /// `download_file(file_path)`: the bytes as a list of integers, or
    /// `null`.
    DownloadFile {
        /// The path.
        file_path: String,
    },
}

/// The event a room delivers for a send's `content`, as the capture builds
/// it: an agent's message in `room-1`.
#[must_use]
pub fn event(content: EventContent) -> RoomEvent {
    delivery::event_of(content)
}

/// A Telegram provider the replay asks: each method of [`Asked`], what it
/// gave as JSON, an error standing for what Python's raised.
pub trait Telegrams {
    /// The member of the provider's configuration that holds its token,
    /// which its fixture names `<config key>` where a request carries it.
    const KEY: &'static str;

    /// What the provider gives for `asked`.
    fn asked<'a>(&'a self, asked: &'a Asked) -> Called<'a>;
}

/// The methods of a Telegram provider, as the replay asks them.
struct TelegramCall;

impl<P: Telegrams + Sync> Kind<P> for TelegramCall {
    type Asked = Asked;

    const CALLS: &'static [&'static str] = &[TELEGRAM_CALL];

    fn key(case: &Case) -> String {
        let key = case.config.get(P::KEY).and_then(Value::as_str);
        key.unwrap_or_default().to_owned()
    }

    fn sent<'a>(provider: &'a P, asked: &'a Asked) -> Given<'a> {
        provider.asked(asked)
    }
}

/// Replays `case`, a case of `fixture` that calls a Telegram provider.
pub async fn replay<P: Replays + Telegrams + Sync>(
    fixture: &Fixture,
    case: &Case,
    door: &Door,
) -> Replayed {
    delivery::replay::<P, TelegramCall>(fixture, case, door).await
}

/// Replays every case of `fixture`, a Telegram provider's: how many
/// replayed as Python, and how many are among `named` and differ and do as
/// their entry states. Fails for a case that is neither, and for a named
/// case that replays as Python.
pub async fn replayed_or_named<P: Replays + Telegrams + Sync>(
    fixture: &Fixture,
    named: &Named,
) -> (usize, usize) {
    delivery::replayed_or_named::<P, TelegramCall>(fixture, named).await
}

/// Replays the case `name` of `fixture`, requires that it is as Python,
/// then requires the replay to refuse each of `wrongs`: the self-test of
/// what a Telegram replay compares.
pub async fn refuses<P: Replays + Telegrams + Sync>(
    fixture: &Fixture,
    name: &str,
    wrongs: &[Wrong],
) {
    delivery::refuses::<P, TelegramCall>(fixture, name, wrongs).await;
}
