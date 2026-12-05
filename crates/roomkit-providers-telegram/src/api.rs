//! The Telegram Bot API, as methods: Python's `TelegramBotAPI`, on the
//! shared client.
//!
//! Every method answers with a [`ProviderResult`], read as Python reads
//! it: `error` is `telegram_<code>` where Telegram refused (its words in
//! `metadata["description"]`), `http_<status>` where the refusal carried no
//! Bot API body, `timeout` where nothing came back in time,
//! `invalid_response` where the answer was not the shape the method
//! promises, and the name of what httpx raises where the request got no
//! answer (`ConnectError`, `ReadError`, `RemoteProtocolError`:
//! [`httpx_raised`]). The bot's token is in every request's path: nothing
//! the provider hands on holds it.
//!
//! Two differences are named. A proxy that refuses to carry a request is a
//! `ConnectError` here, where httpx raises a `ProxyError`: the client does
//! not tell it from a connection that could not be made. An answer past
//! what the client reads of one is `invalid_response`, a bound Python's
//! client does not set.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit_ai::ProviderError;
use roomkit_core::model::{Metadata, ProviderResult};
use roomkit_providers_client::delivery::{
    self, json_of, python_str, record_send_ms, refused_as_said,
};
use roomkit_providers_client::failure::{httpx_raised, own, retryable_status};
use roomkit_providers_client::multipart::{self, Part};
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{
    Answered, Call, Client, Exit, Failure, Settings, Timeouts, tried_again,
};
use serde_json::{Map, Value, json};

use crate::TelegramConfig;

/// The name of the provider's failures.
pub(crate) const PROVIDER: &str = "telegram";

/// The name `RoomKit` knows the provider by, which its measures are
/// written under: Python's class.
pub(crate) const NAME: &str = "TelegramBotProvider";

/// No answer is waited for again: the provider makes one try, as Python's.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The most an answer is read to: a file the Bot API serves (a local Bot
/// API server serves files up to 2000 MB), which Python reads whole.
const ANSWER_LIMIT: usize = 2000 * 1024 * 1024;

/// The methods whose success is a bare `true`: Python's
/// `_TRUE_RESULT_METHODS`.
const TRUE_RESULT_METHODS: [&str; 7] = [
    "setWebhook",
    "deleteWebhook",
    "leaveChat",
    "sendChatAction",
    "answerCallbackQuery",
    "deleteMessage",
    "deleteMessages",
];

/// What a method's success must hold: Python's `_ResultShape`.
#[derive(Clone, Copy)]
enum Shape {
    /// The bot: `getMe`.
    Bot,
    /// A list of updates: `getUpdates`.
    Updates,
    /// A Message: the sends and the edits.
    Message,
    /// `true`: the other methods.
    True,
}

/// The keywords of [`TelegramBotApi::get_updates`]: Python's `limit=100,
/// offset=None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GetUpdatesOptions {
    /// How many updates to take, at most 100.
    pub limit: i64,
    /// Skip past the updates below this id, confirming them as read.
    pub offset: Option<i64>,
}

impl Default for GetUpdatesOptions {
    fn default() -> Self {
        Self {
            limit: 100,
            offset: None,
        }
    }
}

/// The keywords of [`TelegramBotApi::set_webhook`]: Python's
/// `secret=None, allowed_updates=None, drop_pending_updates=False`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetWebhookOptions {
    /// The secret Telegram echoes on every request; the configuration's
    /// when `None`. An accepted one becomes the one the provider checks.
    pub secret: Option<String>,
    /// The update kinds to receive; Telegram's own choice when `None`.
    pub allowed_updates: Option<Vec<String>>,
    /// Whether what queued up while no webhook was registered is dropped.
    pub drop_pending_updates: bool,
}

/// The keywords of [`TelegramBotApi::edit_message_text`]: Python's
/// `reply_markup=None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditMessageTextOptions {
    /// The message's new keyboard; left alone when `None`.
    pub reply_markup: Option<Map<String, Value>>,
}

/// A request's body: JSON, or a multipart form with a file.
pub(crate) enum Body {
    Json(Value),
    Multipart(Vec<Part>),
}

/// The Telegram Bot API with a bot token: Python's `TelegramBotAPI`.
#[derive(Clone)]
pub struct TelegramBotApi {
    pub(crate) config: Arc<TelegramConfig>,
    /// Where the methods are answered, ending in `/`: `<server>/bot<token>/`.
    methods: reqwest::Url,
    /// Where files are downloaded from, ending in `/`.
    files: reqwest::Url,
    headers: HeaderMap,
    pub(crate) client: Client,
    pub(crate) exit: Arc<Exit>,
    /// The secret a webhook is checked against: the configuration's, then
    /// the last one Telegram accepted (Python's `_webhook_secret`).
    pub(crate) webhook_secret: Arc<Mutex<Option<String>>>,
}

impl std::fmt::Debug for TelegramBotApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramBotApi")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl TelegramBotApi {
    /// The Bot API of the bot `config` names.
    ///
    /// # Errors
    ///
    /// A failure before any request: a server Python's validator refuses
    /// (over plain HTTP to another machine, with user information, with no
    /// scheme or no host), a token that makes no URL, or a client that
    /// could not be built.
    pub fn new(config: TelegramConfig) -> Result<Self, ProviderError> {
        Self::built(config).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(config: TelegramConfig) -> Result<Self, Failure> {
        roomkit_providers_http::validate_api_base_url(&config.api_base_url)
            .map_err(Failure::before_request)?;
        let methods = reqwest::Url::parse(&format!("{}/", config.base_url()))
            .map_err(|_| Failure::unbuilt("its Bot API endpoint is no URL the client sends to"))?;
        let files = reqwest::Url::parse(&format!("{}/", config.file_base_url()))
            .map_err(|_| Failure::unbuilt("its file endpoint is no URL the client sends to"))?;
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: tried_again!("roomkit::providers::telegram"),
        };
        let mut client = Client::new(settings)?;
        client.read_up_to(ANSWER_LIMIT, ANSWER_LIMIT);
        let keys = [config.bot_token.clone()];
        let exit = client.exit(PROVIDER, keys, [config.bot_token.as_str()], &methods);
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        let webhook_secret = config.webhook_secret.clone();
        Ok(Self {
            config: Arc::new(config),
            methods,
            files,
            headers,
            client,
            exit: Arc::new(exit),
            webhook_secret: Arc::new(Mutex::new(webhook_secret)),
        })
    }

    /// Sends the requests to `address` instead, over plain HTTP: a test's
    /// fake of the server.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        let moved = self
            .client
            .pointed_at([&mut self.methods, &mut self.files], address);
        assert!(moved, "the endpoints are pointed at the fake");
    }

    /// The API as a replay of recorded cases drives it, outside this
    /// crate's tests: its requests go to `fake`, a local fake of the
    /// server, over plain HTTP, to the paths they had.
    ///
    /// # Errors
    ///
    /// A `fake` that is no loopback address: a replay sends nothing off the
    /// machine.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    pub fn replaying(mut self, fake: std::net::SocketAddr) -> Result<Self, ProviderError> {
        let urls = [&mut self.methods, &mut self.files];
        let moved = roomkit_providers_client::replayed_at(urls, fake);
        moved.map_err(|failure| self.exit.leave(&failure))?;
        Ok(self)
    }

    /// The secret a webhook is checked against now.
    pub(crate) fn current_secret(&self) -> Option<String> {
        self.webhook_secret
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Identifies the bot behind the token: Python's `get_me()`
    /// (`getMe`). On success `metadata["result"]` holds the bot.
    pub async fn get_me(&self) -> ProviderResult {
        self.request("getMe", Body::Json(json!({})), Some(Shape::Bot), true)
            .await
    }

    /// Pulls pending updates: Python's `get_updates(limit=100,
    /// offset=None)` (`getUpdates`). On success `metadata["result"]` is the
    /// list of raw updates.
    pub async fn get_updates(&self, options: GetUpdatesOptions) -> ProviderResult {
        let mut payload = json!({"limit": options.limit});
        if let Some(offset) = options.offset {
            set(&mut payload, "offset", json!(offset));
        }
        let shape = Some(Shape::Updates);
        self.request("getUpdates", Body::Json(payload), shape, true)
            .await
    }

    /// Registers the URL Telegram posts updates to: Python's
    /// `set_webhook(url, secret=None, allowed_updates=None,
    /// drop_pending_updates=False)` (`setWebhook`). A secret Telegram
    /// accepted becomes the one [`verify_signature`] checks.
    ///
    /// [`verify_signature`]: roomkit::providers::telegram::TelegramProvider::verify_signature
    pub async fn set_webhook(&self, url: &str, options: SetWebhookOptions) -> ProviderResult {
        let secret = options.secret.or_else(|| self.current_secret());
        let mut payload = json!({"url": url});
        if let Some(secret) = secret.as_deref().filter(|s| !s.is_empty()) {
            set(&mut payload, "secret_token", json!(secret));
        }
        if let Some(allowed) = options.allowed_updates {
            set(&mut payload, "allowed_updates", json!(allowed));
        }
        if options.drop_pending_updates {
            set(&mut payload, "drop_pending_updates", json!(true));
        }
        let result = self.api_call("setWebhook", payload).await;
        if result.success {
            *self
                .webhook_secret
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = secret;
        }
        result
    }

    /// Stops Telegram posting updates: Python's
    /// `delete_webhook(drop_pending_updates=False)` (`deleteWebhook`).
    pub async fn delete_webhook(&self, drop_pending_updates: bool) -> ProviderResult {
        let payload = if drop_pending_updates {
            json!({"drop_pending_updates": true})
        } else {
            json!({})
        };
        self.api_call("deleteWebhook", payload).await
    }

    /// Leaves a group, a supergroup or a channel: Python's
    /// `leave_chat(chat_id)` (`leaveChat`).
    pub async fn leave_chat(&self, chat_id: &str) -> ProviderResult {
        self.api_call("leaveChat", json!({"chat_id": chat_id}))
            .await
    }

    /// Sends text as it stands, no Markdown rendered: Python's
    /// `send_message(chat_id, text)` (`sendMessage`).
    pub async fn send_message(&self, chat_id: &str, text: &str) -> ProviderResult {
        let payload = json!({"chat_id": chat_id, "text": text});
        self.api_call("sendMessage", payload).await
    }

    /// Sends a message Telegram opens a reply box under: Python's
    /// `send_force_reply(chat_id, text)`.
    pub async fn send_force_reply(&self, chat_id: &str, text: &str) -> ProviderResult {
        let payload = json!({
            "chat_id": chat_id,
            "text": text,
            "reply_markup": {"force_reply": true},
        });
        self.api_call("sendMessage", payload).await
    }

    /// Shows a transient status: Python's `send_chat_action(chat_id,
    /// action="typing")` (`sendChatAction`).
    pub async fn send_chat_action(&self, chat_id: &str, action: &str) -> ProviderResult {
        let payload = json!({"chat_id": chat_id, "action": action});
        self.api_call("sendChatAction", payload).await
    }

    /// Acknowledges an inline-button press: Python's
    /// `answer_callback_query(callback_query_id, text="")`
    /// (`answerCallbackQuery`); a `text` flashes as a toast.
    pub async fn answer_callback_query(
        &self,
        callback_query_id: &str,
        text: &str,
    ) -> ProviderResult {
        let mut payload = json!({"callback_query_id": callback_query_id});
        if !text.is_empty() {
            set(&mut payload, "text", json!(text));
        }
        self.api_call("answerCallbackQuery", payload).await
    }

    /// Rewrites a message already in the chat: Python's
    /// `edit_message_text(chat_id, message_id, text, reply_markup=None)`
    /// (`editMessageText`). `message_id` is an integer or a text, as
    /// Python takes it.
    pub async fn edit_message_text(
        &self,
        chat_id: &str,
        message_id: &Value,
        text: &str,
        options: EditMessageTextOptions,
    ) -> ProviderResult {
        let mut payload = json!({"chat_id": chat_id, "message_id": message_id, "text": text});
        if let Some(markup) = options.reply_markup {
            set(&mut payload, "reply_markup", Value::Object(markup));
        }
        self.api_call("editMessageText", payload).await
    }

    /// Replaces a message's keyboard and nothing else: Python's
    /// `edit_message_reply_markup(chat_id, message_id, reply_markup)`
    /// (`editMessageReplyMarkup`).
    pub async fn edit_message_reply_markup(
        &self,
        chat_id: &str,
        message_id: &Value,
        reply_markup: Map<String, Value>,
    ) -> ProviderResult {
        let payload = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "reply_markup": reply_markup,
        });
        self.api_call("editMessageReplyMarkup", payload).await
    }

    /// Resolves an inbound `file_id` to a Bot API file path: Python's
    /// `get_file(file_id)`. `None` where Telegram refused the file (past
    /// 20 MB, among others) or the call failed.
    pub async fn get_file(&self, file_id: &str) -> Option<String> {
        let url = self.methods.join("getFile").ok()?;
        let body = serde_json::to_vec(&json!({"file_id": file_id})).ok()?;
        let headers = json_headers(&self.headers);
        let call = Call {
            url: &url,
            headers: &headers,
            body: Some(&body),
            token: None,
        };
        let answered = self.client.answer(call).await.ok()?;
        if !(200..300).contains(&answered.status) {
            return None;
        }
        let body = json_of(&answered.body)?;
        let body = body.as_object()?;
        if body.get("ok") != Some(&Value::Bool(true)) {
            return None;
        }
        let path = body
            .get("result")?
            .as_object()?
            .get("file_path")?
            .as_str()?;
        (!path.is_empty()).then(|| path.to_owned())
    }

    /// Downloads the bytes behind a path [`get_file`](Self::get_file)
    /// gave: Python's `download_file(file_path)`. `None` where the download
    /// failed.
    pub async fn download_file(&self, file_path: &str) -> Option<Vec<u8>> {
        let url = reqwest::Url::parse(&format!("{}{file_path}", self.files)).ok()?;
        let call = Call {
            url: &url,
            headers: &self.headers,
            body: None,
            token: None,
        };
        let answered = self.client.answer(call).await.ok()?;
        (200..300)
            .contains(&answered.status)
            .then_some(answered.body)
    }

    /// Python's `_api_call(method, payload)`: a JSON request whose success
    /// is a bare `true` or a Message, by the method.
    pub(crate) async fn api_call(&self, method: &str, payload: Value) -> ProviderResult {
        let shape = if TRUE_RESULT_METHODS.contains(&method) {
            Shape::True
        } else {
            Shape::Message
        };
        self.request(method, Body::Json(payload), Some(shape), false)
            .await
    }

    /// Python's `_api_upload(method, data, files)`: a multipart request
    /// whose success is a Message.
    pub(crate) async fn api_upload(&self, method: &str, parts: Vec<Part>) -> ProviderResult {
        let shape = Some(Shape::Message);
        self.request(method, Body::Multipart(parts), shape, false)
            .await
    }

    /// Python's `_request`: one try of `method`, its answer read as Python
    /// reads it.
    async fn request(
        &self,
        method: &str,
        body: Body,
        shape: Option<Shape>,
        want_result: bool,
    ) -> ProviderResult {
        let Ok(url) = self.methods.join(method) else {
            return delivery::failed("invalid_response");
        };
        let (headers, bytes) = match body {
            Body::Json(value) => {
                let bytes = serde_json::to_vec(&value).unwrap_or_default();
                (json_headers(&self.headers), bytes)
            }
            Body::Multipart(parts) => {
                let Ok((content_type, bytes)) = multipart::encoded(&parts) else {
                    return delivery::failed("invalid_response");
                };
                let mut headers = self.headers.clone();
                if let Ok(value) = HeaderValue::from_str(&content_type) {
                    headers.insert(CONTENT_TYPE, value);
                }
                (headers, bytes)
            }
        };
        let call = Call {
            url: &url,
            headers: &headers,
            body: Some(&bytes),
            token: None,
        };
        let started = Instant::now();
        let answered = match self.client.answer(call).await {
            Ok(answered) => answered,
            Err(failure) => return unanswered(&failure),
        };
        if !(200..300).contains(&answered.status) {
            return refused_by(&self.exit, &answered);
        }
        let Some(answer) = json_of(&answered.body) else {
            return unreadable();
        };
        record_send_ms(NAME, started);
        result_of(answer, shape, want_result)
    }
}

/// Sets `key` of the JSON object `payload` to `value`.
pub(crate) fn set(payload: &mut Value, key: &str, value: Value) {
    if let Value::Object(members) = payload {
        members.insert(key.to_owned(), value);
    }
}

/// The headers of a JSON request.
fn json_headers(base: &HeaderMap) -> HeaderMap {
    let mut headers = base.clone();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers
}

/// Python's `_unreadable`: a success whose body the provider cannot read,
/// final, since Telegram may have sent the message (RFC §6.7).
fn unreadable() -> ProviderResult {
    delivery::final_refusal("invalid_response")
}

/// The result of a request that got no answer: `timeout`, or the name of
/// what httpx raises, never its words (they name the URL, which holds the
/// token).
fn unanswered(failure: &Failure) -> ProviderResult {
    let label = match failure.transport_of() {
        Some(transport) if transport.timed_out => "timeout",
        Some(transport) => httpx_raised(transport).class,
        None => "invalid_response",
    };
    delivery::failed(label)
}

/// Python's `_parse_error`: an answer whose status is no success, read as
/// the Bot API's error (`telegram_<error_code>`, the status where it names
/// none, and its `description`), or `http_<status>` where its body is no
/// JSON object; declared retryable by the status.
fn refused_by(exit: &Exit, answered: &Answered) -> ProviderResult {
    let status = answered.status;
    delivery::refused_with_status(status, said_by(exit, answered))
}

/// What `answered`, an answer whose status is no success, says of the
/// refusal, as `refused_by` reads it.
fn said_by(exit: &Exit, answered: &Answered) -> ProviderResult {
    let status = answered.status;
    let Some(Value::Object(body)) = json_of(&answered.body) else {
        return delivery::failed(format!("http_{status}"));
    };
    let code = body
        .get("error_code")
        .map_or_else(|| status.to_string(), python_str);
    let description = body
        .get("description")
        .cloned()
        .unwrap_or_else(|| Value::from(""));
    let data = Metadata::from_iter([("description".to_owned(), description)]);
    refused_as_said(exit, &format!("telegram_{code}"), data)
}

/// An integer, not a boolean: Python's `is_int`.
fn is_int(value: Option<&Value>) -> bool {
    value.is_some_and(|value| value.is_i64() || value.is_u64())
}

/// Python's `_valid_result(result, shape)`.
fn valid(result: &Value, shape: Shape) -> bool {
    match shape {
        Shape::True => result == &Value::Bool(true),
        Shape::Message => result
            .as_object()
            .is_some_and(|m| is_int(m.get("message_id"))),
        Shape::Bot => result.as_object().is_some_and(|bot| {
            is_int(bot.get("id"))
                && bot.get("is_bot").is_some_and(Value::is_boolean)
                && bot.get("first_name").is_some_and(Value::is_string)
        }),
        Shape::Updates => result.as_array().is_some_and(|updates| {
            updates.iter().all(|update| {
                update
                    .as_object()
                    .is_some_and(|u| is_int(u.get("update_id")))
            })
        }),
    }
}

/// The result an answer of success says, as Python's `_request` reads it.
fn result_of(answer: Value, shape: Option<Shape>, want_result: bool) -> ProviderResult {
    let Value::Object(mut answer) = answer else {
        return unreadable();
    };
    if answer.get("ok") != Some(&Value::Bool(true)) {
        let code = answer.get("error_code").filter(|code| is_int(Some(code)));
        let Some(code) = code else {
            return unreadable();
        };
        let description = answer
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("");
        // Telegram's error_code is the HTTP status it stands for.
        let status = code.as_u64().and_then(|code| u16::try_from(code).ok());
        let retryable = status.is_some_and(retryable_status);
        let mut result = delivery::failed(format!("telegram_{code}"));
        result.metadata = Metadata::from_iter([
            ("description".to_owned(), json!(description)),
            ("retryable".to_owned(), json!(retryable)),
        ]);
        return result;
    }
    let Some(result) = answer.remove("result") else {
        return unreadable();
    };
    if shape.is_some_and(|shape| !valid(&result, shape)) {
        return unreadable();
    }
    let message_id = result.as_object().map_or_else(String::new, |m| {
        m.get("message_id").map_or_else(String::new, python_str)
    });
    let mut taken = ProviderResult {
        provider_message_id: Some(message_id),
        ..ProviderResult::new(true)
    };
    if want_result {
        taken.metadata = Metadata::from_iter([("result".to_owned(), result)]);
    }
    taken
}

/// The failure of an answer the client reads as a refusal: never used,
/// since the provider reads every answer itself ([`Client::answer`]).
fn refused(status: u16, _body: &[u8]) -> Failure {
    Failure::said(vec![own(format!("http_{status}"))], false, Some(status))
}
