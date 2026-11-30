//! Telegram's Bot API part: its configuration, how its provider is built,
//! its Bot API methods and readers, and the names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use roomkit_providers_telegram::{
    EditMessageTextOptions, GetUpdatesOptions, SetWebhookOptions, TelegramCallback, TelegramConfig,
    entity_text, mentions_bot, parse_telegram_callback, parse_telegram_message,
    parse_telegram_update, parse_telegram_webhook,
};
use serde_json::{Map, Value, json};

use crate::sms_vendor::Keys;
use crate::telegram_vendor::{Answering, Downloading, TelegramVendor};

/// Telegram's Bot API provider.
#[derive(Debug)]
pub(crate) struct TelegramBot;

/// A keyword of a call the Python module always passes: refused as
/// Python's `TypeError` where it is missing or of another type.
fn text<'a>(arguments: &'a Metadata, name: &str) -> Result<&'a str, ChannelError> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| ChannelError::from(RoomKitError::Type(format!("{name} must be a str"))))
}

/// A keyword that is an object, or `None` where it is null or missing.
fn object_or_none(arguments: &Metadata, name: &str) -> Option<Map<String, Value>> {
    arguments.get(name).and_then(Value::as_object).cloned()
}

/// A keyword's value as JSON (`null` where it is missing).
fn value<'a>(arguments: &'a Metadata, name: &str) -> &'a Value {
    arguments.get(name).unwrap_or(&Value::Null)
}

fn written(result: impl serde::Serialize) -> Result<Value, ChannelError> {
    serde_json::to_value(result).map_err(|error| {
        ChannelError::from(RoomKitError::Value(format!(
            "an answer does not write: {error}"
        )))
    })
}

/// The Bot API method `method` of `provider`, called with `arguments`.
async fn called(
    provider: &roomkit_providers_telegram::TelegramBot,
    method: &str,
    arguments: &Metadata,
) -> Result<Value, ChannelError> {
    let chat = || text(arguments, "chat_id");
    match method {
        "get_me" => written(provider.get_me().await),
        "get_updates" => {
            let options = GetUpdatesOptions {
                limit: value(arguments, "limit").as_i64().unwrap_or(100),
                offset: value(arguments, "offset").as_i64(),
            };
            written(provider.get_updates(options).await)
        }
        "set_webhook" => {
            let allowed = value(arguments, "allowed_updates").as_array().map(|kinds| {
                let kinds = kinds.iter().filter_map(Value::as_str).map(str::to_owned);
                kinds.collect()
            });
            let options = SetWebhookOptions {
                secret: value(arguments, "secret").as_str().map(str::to_owned),
                allowed_updates: allowed,
                drop_pending_updates: value(arguments, "drop_pending_updates") == &json!(true),
            };
            written(provider.set_webhook(text(arguments, "url")?, options).await)
        }
        "delete_webhook" => {
            let drop = value(arguments, "drop_pending_updates") == &json!(true);
            written(provider.delete_webhook(drop).await)
        }
        "leave_chat" => written(provider.leave_chat(chat()?).await),
        "send_message" => written(
            provider
                .send_message(chat()?, text(arguments, "text")?)
                .await,
        ),
        "send_force_reply" => written(
            provider
                .send_force_reply(chat()?, text(arguments, "text")?)
                .await,
        ),
        "send_chat_action" => written(
            provider
                .send_chat_action(chat()?, text(arguments, "action")?)
                .await,
        ),
        "answer_callback_query" => {
            let query = text(arguments, "callback_query_id")?;
            written(
                provider
                    .answer_callback_query(query, text(arguments, "text")?)
                    .await,
            )
        }
        "edit_message_text" => {
            let options = EditMessageTextOptions {
                reply_markup: object_or_none(arguments, "reply_markup"),
            };
            let message = value(arguments, "message_id");
            let edited =
                provider.edit_message_text(chat()?, message, text(arguments, "text")?, options);
            written(edited.await)
        }
        "edit_message_reply_markup" => {
            let markup = object_or_none(arguments, "reply_markup").unwrap_or_default();
            let message = value(arguments, "message_id");
            written(
                provider
                    .edit_message_reply_markup(chat()?, message, markup)
                    .await,
            )
        }
        "get_file" => written(provider.get_file(text(arguments, "file_id")?).await),
        other => Err(ChannelError::from(RoomKitError::Value(format!(
            "the Bot API has no method {other}"
        )))),
    }
}

/// A callback as Python's dataclass's fields.
fn callback_form(callback: &TelegramCallback) -> Value {
    json!({
        "id": callback.id,
        "data": callback.data,
        "sender_id": callback.sender_id,
        "chat_id": callback.chat_id,
        "message_id": callback.message_id,
        "message_text": callback.message_text,
    })
}

/// What the reader `function` gives of `arguments`, its dataclasses as
/// their fields.
fn read(function: &str, arguments: &Metadata) -> Result<Value, ChannelError> {
    let object = |name: &str| {
        value(arguments, name)
            .as_object()
            .cloned()
            .unwrap_or_default()
    };
    let read = match function {
        "parse_telegram_message" => match parse_telegram_message(value(arguments, "msg")) {
            None => Value::Null,
            Some(parts) => json!({
                "content": parts.content,
                "metadata": parts.metadata,
                "message_id": parts.message_id,
                "sender_id": parts.sender_id,
                "entities": parts.entities,
                "reply_to_message_id": parts.reply_to_message_id,
                "media_group_id": parts.media_group_id,
            }),
        },
        "parse_telegram_update" => match parse_telegram_update(value(arguments, "payload")) {
            None => Value::Null,
            Some(update) => json!({
                "message": update.message,
                "edited": update.edited,
                "callback": update.callback.as_ref().map(callback_form),
            }),
        },
        "parse_telegram_callback" => callback_form(&parse_telegram_callback(&object("cq"))),
        "entity_text" => {
            let text = value(arguments, "text").as_str().unwrap_or_default();
            json!(entity_text(text, &object("entity")))
        }
        "mentions_bot" => {
            let username = value(arguments, "bot_username").as_str();
            let id = value(arguments, "bot_id").as_i64();
            json!(mentions_bot(&object("msg"), username, id))
        }
        other => {
            return Err(ChannelError::from(RoomKitError::Value(format!(
                "Telegram has no reader {other}"
            ))));
        }
    };
    Ok(read)
}

impl TelegramVendor for TelegramBot {
    type Config = TelegramConfig;
    type Provider = roomkit_providers_telegram::TelegramBot;

    const NAME: &'static str = "botapi";
    const RECORDED_AS: &'static str = "TelegramBotProvider";
    const LABEL: &'static str = "telegram";

    fn keyed(mut config: TelegramConfig, keys: &Keys) -> TelegramConfig {
        config.bot_token = keys.get("bot_token").cloned().flatten().unwrap_or_default();
        config.webhook_secret = keys.get("webhook_secret").cloned().flatten();
        config
    }

    fn built(config: TelegramConfig) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(config)
    }

    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError> {
        provider.replaying(fake)
    }

    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Result<Vec<InboundMessage>, ChannelError> {
        Ok(parse_telegram_webhook(payload, channel_id))
    }

    fn api_call<'a>(
        provider: &'a Self::Provider,
        method: &'a str,
        arguments: &'a Metadata,
    ) -> Answering<'a> {
        Box::pin(called(provider, method, arguments))
    }

    fn download<'a>(provider: &'a Self::Provider, file_path: &'a str) -> Downloading<'a> {
        Box::pin(provider.download_file(file_path))
    }

    fn read(function: &str, arguments: &Metadata) -> Result<Value, ChannelError> {
        read(function, arguments)
    }
}
