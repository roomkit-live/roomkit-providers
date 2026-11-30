//! The provider held to the cases captured on RoomKit's Python
//! `TelegramBotProvider` (`tests/fixtures/python_telegram_cases.json`,
//! `python_telegram_signature_cases.json`,
//! `python_telegram_inbound_cases.json` and
//! `python_telegram_reader_cases.json`, written by
//! `scripts/generate_telegram_cases.py`): the same requests sent and the
//! same result given by each method, the same decision of a secret token,
//! the same messages read of an Update, the same answer of each reader.

use std::net::SocketAddr;

use roomkit::ChannelError;
use roomkit::providers::telegram::TelegramProvider;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_client::Client;
use roomkit_providers_client::harness::named::{Does, Instead, Named};
use roomkit_providers_client::harness::self_test::REQUEST;
use roomkit_providers_client::harness::sms::webhook::{
    self, Check, Checks, FAILURE, SIGNATURE, decided, parsed_all,
};
use roomkit_providers_client::harness::telegram::{
    Asked, Called, MEASURES, RESULT, Telegrams, UNBUILT, event, refuses, replayed_or_named,
};
use roomkit_providers_client::harness::{Fixture, Replays};
use serde_json::{Map, Value, json};

use crate::{
    EditMessageTextOptions, GetUpdatesOptions, SetWebhookOptions, TelegramBot, TelegramConfig,
    entity_text, mentions_bot, parse_telegram_callback, parse_telegram_message,
    parse_telegram_update, parse_telegram_webhook,
};

const FIXTURE: &str = include_str!("../tests/fixtures/python_telegram_cases.json");
const SIGNATURES: &str = include_str!("../tests/fixtures/python_telegram_signature_cases.json");
const INBOUND: &str = include_str!("../tests/fixtures/python_telegram_inbound_cases.json");
const READERS: &str = include_str!("../tests/fixtures/python_telegram_reader_cases.json");

impl Replays for TelegramBot {
    const KEY_HEADER: &'static str = "authorization";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let config: TelegramConfig = serde_json::from_value(config.clone()).map_err(|refused| {
            ProviderError::new(refused.to_string(), ProviderErrorOptions::default())
        })?;
        Self::new(config)
    }

    fn client(&mut self) -> &mut Client {
        self.client_mut()
    }

    fn point_at(&mut self, fake: SocketAddr) {
        Self::point_at(self, fake);
    }
}

/// A `ChannelError` as the error a replay compares.
fn provider_error(error: ChannelError) -> ProviderError {
    match error.downcast::<ProviderError>() {
        Ok(error) => *error,
        Err(other) => ProviderError::new(other.to_string(), ProviderErrorOptions::default()),
    }
}

/// What `verify_signature` decided, as the capture writes it: the boolean,
/// or the words of the error.
fn verdict(decision: Result<bool, ChannelError>) -> Value {
    match decision {
        Ok(verified) => json!(verified),
        Err(error) => json!({"error": error.to_string()}),
    }
}

fn written(result: impl serde::Serialize) -> Value {
    serde_json::to_value(result).unwrap_or_default()
}

impl Telegrams for TelegramBot {
    const KEY: &'static str = "bot_token";

    fn asked<'a>(&'a self, asked: &'a Asked) -> Called<'a> {
        Box::pin(async move {
            let given = match asked {
                Asked::Send { content, to } => {
                    let event = event(content.clone());
                    let sent = TelegramProvider::send(self, &event, to).await;
                    written(sent.map_err(provider_error)?)
                }
                Asked::GetMe {} => written(self.get_me().await),
                Asked::GetUpdates { limit, offset } => {
                    let options = GetUpdatesOptions {
                        limit: *limit,
                        offset: *offset,
                    };
                    written(self.get_updates(options).await)
                }
                Asked::SetWebhook {
                    url,
                    secret,
                    allowed_updates,
                    drop_pending_updates,
                    then_verify,
                } => {
                    let options = SetWebhookOptions {
                        secret: secret.clone(),
                        allowed_updates: allowed_updates.clone(),
                        drop_pending_updates: *drop_pending_updates,
                    };
                    let set = written(self.set_webhook(url, options).await);
                    match then_verify {
                        None => set,
                        Some(token) => {
                            let decision = self.verify_signature(b"{}", token);
                            json!({"set": set, "verified": verdict(decision)})
                        }
                    }
                }
                Asked::DeleteWebhook {
                    drop_pending_updates,
                } => written(self.delete_webhook(*drop_pending_updates).await),
                Asked::LeaveChat { chat_id } => written(self.leave_chat(chat_id).await),
                Asked::SendMessage { chat_id, text } => {
                    written(self.send_message(chat_id, text).await)
                }
                Asked::SendForceReply { chat_id, text } => {
                    written(self.send_force_reply(chat_id, text).await)
                }
                Asked::SendChatAction { chat_id, action } => {
                    written(self.send_chat_action(chat_id, action).await)
                }
                Asked::AnswerCallbackQuery {
                    callback_query_id,
                    text,
                } => written(self.answer_callback_query(callback_query_id, text).await),
                Asked::EditMessageText {
                    chat_id,
                    message_id,
                    text,
                    reply_markup,
                } => {
                    let options = EditMessageTextOptions {
                        reply_markup: reply_markup.clone(),
                    };
                    written(
                        self.edit_message_text(chat_id, message_id, text, options)
                            .await,
                    )
                }
                Asked::EditMessageReplyMarkup {
                    chat_id,
                    message_id,
                    reply_markup,
                } => {
                    let markup = reply_markup.clone();
                    written(
                        self.edit_message_reply_markup(chat_id, message_id, markup)
                            .await,
                    )
                }
                Asked::GetFile { file_id } => json!({"file_path": self.get_file(file_id).await}),
                Asked::DownloadFile { file_path } => {
                    json!({"content": self.download_file(file_path).await})
                }
            };
            Ok(given)
        })
    }
}

/// Why a text with `rich_messages` is sent otherwise.
const RICH_MESSAGES: &str = "Python sends a text as a Bot API 10.1 Rich Message first \
     (sendRichMessage, its HTML made by telegramify-markdown's telegramify_rich) when the \
     configuration asks for it. That path is not ported yet (lot 14b, HITL 6d59fb1c): the \
     provider sends the text with entities, as Python does where the Rich Message's formatter \
     fails.";

/// Why a connection the fake refuses is named otherwise.
const REFUSED_BY_THE_FAKE: &str = "Python's fake raises httpx's ConnectError, which its \
     result names. The replay's fake takes the connection and closes it unanswered: the \
     connection was made, then lost, which the provider names ReadError, as httpx names a \
     connection lost while its answer is read. A connection the host refuses is named \
     ConnectError.";

/// The cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[],
    only_python: &[],
    by_its_own_rule: &[
        (
            "rich_messages_asked",
            RICH_MESSAGES,
            &["request 0: POST /", "request 0: its body"],
            Instead {
                requests: 1,
                does: Does::Delivers(true, None),
            },
        ),
        (
            "the_connection_refused",
            REFUSED_BY_THE_FAKE,
            &["the result"],
            Instead {
                requests: 1,
                does: Does::Delivers(false, Some("ReadError")),
            },
        ),
    ],
};

#[tokio::test]
async fn every_call_replays_as_python() {
    let fixture = Fixture::read(FIXTURE);
    NAMED.set_apart(&fixture);
    let (as_python, named) = replayed_or_named::<TelegramBot>(&fixture, &NAMED).await;
    assert_eq!((as_python, named), (89, 2));
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_python_did_not_do() {
    let fixture = Fixture::read(FIXTURE);
    refuses::<TelegramBot>(&fixture, "a_plain_text", &RESULT).await;
    refuses::<TelegramBot>(&fixture, "a_plain_text", &MEASURES).await;
    refuses::<TelegramBot>(&fixture, "a_plain_text", &REQUEST).await;
    refuses::<TelegramBot>(&fixture, "a_server_over_plain_http", &UNBUILT).await;
    refuses::<TelegramBot>(&fixture, "no_token", &UNBUILT).await;
}

/// What the provider's `verify_signature` decides of a signature case.
fn verified(case: &Check) -> Option<Value> {
    let config: TelegramConfig = serde_json::from_value(case.config.clone()).unwrap();
    let provider = TelegramBot::new(config).unwrap();
    let signed = case.signed();
    let signature = signed.signature.as_deref().unwrap_or_default();
    let decision = provider.verify_signature(&signed.payload(), signature);
    case.call.eq("verify_signature").then(|| decided(decision))
}

/// What the parser makes of an inbound case's payload.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the webhook replay takes none for a call not ported: every call here is"
)]
fn received(case: &Check) -> Option<Value> {
    let received = case.received();
    let read = parse_telegram_webhook(&received.payload, &received.channel_id);
    Some(json!({ "parse": parsed_all(Ok::<_, String>(read)) }))
}

/// The signature and webhook cases decided otherwise than Python: none.
const NONE_NAMED: webhook::Named = webhook::Named {
    questioned_otherwise: &[],
    by_its_own_rule: &[],
    not_ported: &[],
};

#[test]
fn every_secret_token_is_decided_as_python() {
    let checks = Checks::read(SIGNATURES);
    NONE_NAMED.set_apart(&checks);
    let (as_python, named) = webhook::replayed_or_named(&checks, &NONE_NAMED, verified);
    assert_eq!((as_python, named), (9, 0));
}

#[test]
fn every_update_is_read_as_python() {
    let checks = Checks::read(INBOUND);
    NONE_NAMED.set_apart(&checks);
    let (as_python, named) = webhook::replayed_or_named(&checks, &NONE_NAMED, received);
    assert_eq!((as_python, named), (35, 0));
}

// The replay compares what it says it compares: each wrong refused.
#[test]
fn the_webhook_replay_refuses_what_python_did_not_do() {
    let signatures = Checks::read(SIGNATURES);
    webhook::refuses(&signatures, "the_token", verified, &SIGNATURE);
    webhook::refuses(&signatures, "no_secret", verified, &FAILURE);
}

/// A member of a reader case's request.
fn argument<'a>(request: &'a Value, name: &str) -> &'a Value {
    &request[name]
}

fn object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

/// What the port's reader gives for a reader case, as the capture writes
/// Python's.
fn read(call: &str, request: &Value) -> Value {
    match call {
        "parse_telegram_message" => {
            let parts = parse_telegram_message(argument(request, "msg"));
            parts.map_or(Value::Null, |parts| {
                json!({
                    "content": parts.content,
                    "metadata": parts.metadata,
                    "message_id": parts.message_id,
                    "sender_id": parts.sender_id,
                    "entities": parts.entities,
                    "reply_to_message_id": parts.reply_to_message_id,
                    "media_group_id": parts.media_group_id,
                })
            })
        }
        "parse_telegram_update" => {
            let update = parse_telegram_update(argument(request, "payload"));
            update.map_or(Value::Null, |update| {
                json!({
                    "message": update.message,
                    "edited": update.edited,
                    "callback": update.callback.as_ref().map(callback),
                })
            })
        }
        "parse_telegram_callback" => {
            callback(&parse_telegram_callback(&object(argument(request, "cq"))))
        }
        "entity_text" => {
            let text = argument(request, "text").as_str().unwrap_or_default();
            json!(entity_text(text, &object(argument(request, "entity"))))
        }
        "mentions_bot" => {
            let username = argument(request, "bot_username").as_str();
            let id = argument(request, "bot_id").as_i64();
            json!(mentions_bot(
                &object(argument(request, "msg")),
                username,
                id
            ))
        }
        other => panic!("no reader {other}"),
    }
}

fn callback(callback: &crate::TelegramCallback) -> Value {
    json!({
        "id": callback.id,
        "data": callback.data,
        "sender_id": callback.sender_id,
        "chat_id": callback.chat_id,
        "message_id": callback.message_id,
        "message_text": callback.message_text,
    })
}

#[test]
fn every_reader_answers_as_python() {
    let fixture: Value = serde_json::from_str(READERS).unwrap_or_default();
    let cases = fixture["cases"].as_array().cloned().unwrap_or_default();
    assert_eq!(cases.len(), 52, "the fixture holds its cases");
    let mut wrong = Vec::new();
    for case in &cases {
        let expected = &case["expected"]["result"];
        let call = case["call"].as_str().unwrap_or_default();
        let given = read(call, &case["request"]);
        if &given != expected {
            wrong.push(format!("{}: python {expected}, rust {given}", case["name"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
