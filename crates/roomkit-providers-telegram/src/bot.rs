//! The Telegram Bot provider: Python's `TelegramBotProvider`, a room's
//! event turned into a Telegram message and sent through the Bot API
//! ([`TelegramBotApi`]).
//!
//! The translation is Python's: a text's Markdown rendered as Telegram
//! shows it and split under its limit, each long code block sent as a
//! document (`crate::render`), or first as Bot API 10.1 Rich Messages
//! where the configuration asks for `rich_messages`; a rich content's
//! buttons as an inline keyboard; a media sent by the method its MIME type
//! calls for; a location, a video, an audio by theirs. A media linked by an
//! http(s) URL is fetched by Telegram; a `data:` URI's bytes are uploaded
//! with the message (`crate::upload`).

use std::ops::Deref;

use roomkit::providers::telegram::TelegramProvider;
use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::ProviderError;
use roomkit_core::model::{EventContent, Metadata, ProviderResult, RichContent, RoomEvent};
use roomkit_providers_client::delivery;
use roomkit_providers_client::multipart::Part;
use serde_json::{Value, json};

use crate::api::{NAME, TelegramBotApi, set};
use crate::render::{self, MessageEntity, Piece};
use crate::upload::{self, Unsendable, Upload};
use crate::{TelegramConfig, mime};

/// The words a webhook check is refused in with no secret: Python's
/// `ValueError`.
const NO_SECRET: &str =
    "webhook_secret must be configured or registered for signature verification";

/// The words of Python's `hmac.compare_digest` on a text past ASCII.
const NOT_ASCII: &str = "comparing strings with non-ASCII characters is not supported";

/// Telegram's Bot provider: Python's `TelegramBotProvider`, the Bot API's
/// methods ([`TelegramBotApi`], which it derefs to) and the translation of
/// a room's event.
#[derive(Clone, Debug)]
pub struct TelegramBot {
    api: TelegramBotApi,
}

impl Deref for TelegramBot {
    type Target = TelegramBotApi;

    fn deref(&self) -> &TelegramBotApi {
        &self.api
    }
}

impl TelegramBot {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// As [`TelegramBotApi::new`].
    pub fn new(config: TelegramConfig) -> Result<Self, ProviderError> {
        TelegramBotApi::new(config).map(|api| Self { api })
    }

    /// The client the provider sends with, for a replay to pace.
    #[cfg(test)]
    pub(crate) fn client_mut(&mut self) -> &mut roomkit_providers_client::Client {
        &mut self.api.client
    }

    /// Sends the requests to `address` instead: a test's fake.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        self.api.point_at(address);
    }

    /// The provider as a replay drives it: its requests go to `fake`.
    ///
    /// # Errors
    ///
    /// A `fake` that is no loopback address.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    pub fn replaying(self, fake: std::net::SocketAddr) -> Result<Self, ProviderError> {
        self.api.replaying(fake).map(|api| Self { api })
    }

    /// The result of sending `event` to `to`.
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the content is non-exhaustive: any other, now or added later, is sent as its \
                  text, as Python sends it"
    )]
    async fn sent(&self, event: &RoomEvent, to: &str) -> ProviderResult {
        if let Some(file) = FileMedia::of(&event.content) {
            return alone(self.send_file(to, &file).await);
        }
        match &event.content {
            EventContent::Location(location) => {
                let payload = json!({
                    "chat_id": to,
                    "latitude": location.latitude.degrees(),
                    "longitude": location.longitude.degrees(),
                });
                alone(self.api_call("sendLocation", payload).await)
            }
            EventContent::Rich(rich) => alone(self.send_rich(to, rich).await),
            other => self.send_text(to, body_of(other)).await,
        }
    }

    /// Python's `_send_file`: a media by the method its kind calls for, its
    /// link for Telegram to fetch, or its `data:` URI's bytes uploaded as
    /// the file of the method's field in a multipart request; a picture's or
    /// a document's caption with it. A media Telegram cannot be sent is
    /// refused with `invalid_media` before any request.
    async fn send_file(&self, to: &str, file: &FileMedia<'_>) -> ProviderResult {
        let upload = match upload::upload_of(file.url, file.mime_type, file.filename) {
            Ok(upload) => upload,
            Err(Unsendable) => return delivery::final_refusal("invalid_media"),
        };
        let caption = file.caption.filter(|caption| !caption.is_empty());
        let Some(Upload {
            filename,
            content_type,
            data,
        }) = upload
        else {
            let mut payload = json!({"chat_id": to, file.field: file.url});
            if let Some(caption) = caption {
                set(&mut payload, "caption", json!(caption));
            }
            return self.api_call(file.method, payload).await;
        };
        let mut parts = vec![Part::field("chat_id", to)];
        if let Some(caption) = caption {
            parts.push(Part::field("caption", caption));
        }
        parts.push(Part::file(file.field, filename, content_type, data));
        self.api_upload(file.method, parts).await
    }

    /// Python's `_send_rich`: the text (its plain text, else its body)
    /// rendered in one message, its buttons as an inline keyboard.
    async fn send_rich(&self, to: &str, rich: &RichContent) -> ProviderResult {
        let text = rich
            .plain_text
            .as_deref()
            .filter(|plain| !plain.is_empty())
            .unwrap_or(&rich.body);
        if text.is_empty() {
            return delivery::final_refusal("empty_message");
        }
        let (rendered, entities) = render::convert(text);
        let mut payload = json!({"chat_id": to, "text": rendered});
        if !entities.is_empty() {
            set(&mut payload, "entities", entities_json(&entities));
        }
        let keyboard = inline_keyboard(&rich.buttons);
        if !keyboard.is_empty() {
            set(
                &mut payload,
                "reply_markup",
                json!({"inline_keyboard": keyboard}),
            );
        }
        self.api_call("sendMessage", payload).await
    }

    /// Python's `_send_text` and `_send_markdown`: the text rendered and
    /// sent in the messages it splits in, the result naming the first one
    /// and listing every one ([`delivery::fully_sent`]); the text as it
    /// stands where it renders to nothing. With
    /// `rich_messages`, sent as Rich Messages first where that goes.
    async fn send_text(&self, to: &str, text: &str) -> ProviderResult {
        if text.is_empty() {
            return delivery::final_refusal("empty_message");
        }
        if self.config.rich_messages
            && let Some(sent) = self.send_rich_messages(to, text).await
        {
            return sent;
        }
        let pieces = render::telegramify(text);
        if pieces.is_empty() {
            return alone(self.send_message(to, text).await);
        }
        let mut sent = Vec::new();
        for piece in pieces {
            let result = self.send_piece(to, piece).await;
            if !result.success {
                // A retry would send the pieces before it again.
                return delivery::partly_sent(result, &sent);
            }
            sent.push(result);
        }
        delivery::fully_sent(&sent)
    }

    /// Python's `_send_rich_message`: the text sent as the Rich Messages it
    /// converts to (`sendRichMessage`), the result naming the first one
    /// and listing every one.
    /// `None`, for the text to be sent with entities, where it converts to
    /// none or fails to, or where the first send fails and nothing went
    /// out; a later send's failure is the result, final, so that neither
    /// the fallback nor a retry sends a message twice.
    async fn send_rich_messages(&self, to: &str, text: &str) -> Option<ProviderResult> {
        let messages = render::telegramify_rich(text).ok()?;
        if messages.is_empty() {
            return None;
        }
        let mut sent = Vec::new();
        for html in &messages {
            let payload = json!({"chat_id": to, "rich_message": {"html": html}});
            let result = self.api_call("sendRichMessage", payload).await;
            if !result.success {
                return (!sent.is_empty()).then(|| delivery::partly_sent(result, &sent));
            }
            sent.push(result);
        }
        Some(delivery::fully_sent(&sent))
    }

    /// Python's `_send_box`: a text message with its entities, or a file
    /// sent as a document.
    async fn send_piece(&self, to: &str, piece: Piece) -> ProviderResult {
        match piece {
            Piece::Text { text, entities } => {
                let mut payload = json!({"chat_id": to, "text": text});
                if !entities.is_empty() {
                    set(&mut payload, "entities", entities_json(&entities));
                }
                self.api_call("sendMessage", payload).await
            }
            Piece::File {
                file_name,
                file_data,
            } => {
                let content_type = mime::content_type(&file_name);
                let parts = vec![
                    Part::field("chat_id", to),
                    Part::file("document", file_name, content_type, file_data),
                ];
                self.api_upload("sendDocument", parts).await
            }
        }
    }
}

impl TelegramProvider for TelegramBot {
    fn name(&self) -> &str {
        NAME
    }

    /// Sends `event` to the Telegram chat `to`: Python's `send(event,
    /// to)`. A text with nothing to send sends no request: its result says
    /// `empty_message`.
    async fn send(&self, event: &RoomEvent, to: &str) -> Result<ProviderResult, ChannelError> {
        Ok(self.sent(event, to).await)
    }

    /// Whether a webhook came from Telegram: Python's
    /// `verify_signature(payload, signature)`. `signature` is the request's
    /// `X-Telegram-Bot-Api-Secret-Token`, compared in constant time with the
    /// secret last accepted by
    /// [`set_webhook`](TelegramBotApi::set_webhook), at first the
    /// configuration's. `payload` is not read.
    ///
    /// # Errors
    ///
    /// No secret, or an empty one: Python's `ValueError`, in its words; a
    /// signature or a secret past ASCII: Python's `TypeError`, as
    /// `hmac.compare_digest` raises it.
    fn verify_signature(&self, payload: &[u8], signature: &str) -> Result<bool, ChannelError> {
        let _ = payload;
        let secret = self.current_secret().filter(|secret| !secret.is_empty());
        let Some(secret) = secret else {
            return Err(ChannelError::from(RoomKitError::Value(
                NO_SECRET.to_owned(),
            )));
        };
        if !signature.is_ascii() || !secret.is_ascii() {
            return Err(ChannelError::from(RoomKitError::Type(NOT_ASCII.to_owned())));
        }
        Ok(constant_time_eq(signature.as_bytes(), secret.as_bytes()))
    }
}

/// A media Telegram is sent as a file, linked or uploaded: Python's
/// `_FileContent`, with the method and the field `_method_of` names.
struct FileMedia<'a> {
    /// The Bot API method that sends it.
    method: &'static str,
    /// The field the method takes the media in.
    field: &'static str,
    /// Its URL: a link, a `data:` URI, or a reference.
    url: &'a str,
    /// Its media type.
    mime_type: &'a str,
    /// A picture's or a document's file name.
    filename: Option<&'a str>,
    /// A picture's or a document's caption.
    caption: Option<&'a str>,
}

impl<'a> FileMedia<'a> {
    /// `content` as a file, where it is a media: a video by `sendVideo`, an
    /// audio by `sendAudio`, a picture by `sendPhoto` and any other media by
    /// `sendDocument` (Python's `_method_of`).
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the content is non-exhaustive: any other, now or added later, is no file"
    )]
    fn of(content: &'a EventContent) -> Option<Self> {
        let file = |method, field, url: &'a String, mime_type: &'a String| Self {
            method,
            field,
            url,
            mime_type,
            filename: None,
            caption: None,
        };
        match content {
            EventContent::Video(video) => {
                Some(file("sendVideo", "video", &video.url, &video.mime_type))
            }
            EventContent::Audio(audio) => {
                Some(file("sendAudio", "audio", &audio.url, &audio.mime_type))
            }
            EventContent::Media(media) => {
                let (method, field) = if media.mime_type.starts_with("image/") {
                    ("sendPhoto", "photo")
                } else {
                    ("sendDocument", "document")
                };
                Some(Self {
                    filename: media.filename.as_deref(),
                    caption: media.caption.as_deref(),
                    ..file(method, field, &media.url, &media.mime_type)
                })
            }
            _ => None,
        }
    }
}

/// `result`, of a send that went out as one message: a success as
/// [`delivery::fully_sent`] names it, a failure as it is.
fn alone(result: ProviderResult) -> ProviderResult {
    if result.success {
        delivery::fully_sent(&[result])
    } else {
        result
    }
}

/// Whether `a` and `b` are the same bytes, in a time that depends on their
/// lengths alone.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let differs = a
        .iter()
        .zip(b)
        .fold(u8::from(a.len() != b.len()), |acc, (x, y)| acc | (x ^ y));
    differs == 0
}

/// The entities as the Bot API takes them.
fn entities_json(entities: &[MessageEntity]) -> Value {
    Value::Array(entities.iter().map(MessageEntity::to_json).collect())
}

/// Python's truth of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(members)) => !members.is_empty(),
    }
}

/// Python's `_inline_keyboard(buttons)`: each button with a text and a
/// `callback_data` (else a `url`) as a row of its own; the others left out.
fn inline_keyboard(buttons: &[Metadata]) -> Vec<Value> {
    let rows = buttons.iter().filter_map(|button| {
        if !truthy(button.get("text")) {
            return None;
        }
        let member = |name: &str| button.get(name).cloned().unwrap_or_default();
        let mut shown = json!({"text": member("text")});
        if truthy(button.get("callback_data")) {
            set(&mut shown, "callback_data", member("callback_data"));
        } else if truthy(button.get("url")) {
            set(&mut shown, "url", member("url"));
        } else {
            return None;
        }
        Some(json!([shown]))
    });
    rows.collect()
}

/// The text a content sends, as Python's `extract_event_text` reads it:
/// the body of a text, a rich text, a system message or a template that
/// has one; nothing for any other content.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the content is non-exhaustive: one of no body, now or added later, sends nothing, \
              as Python's reads no body"
)]
fn body_of(content: &EventContent) -> &str {
    match content {
        EventContent::Text(text) => &text.body,
        EventContent::Rich(rich) => &rich.body,
        EventContent::System(system) => &system.body,
        EventContent::Template(template) => template.body.as_deref().unwrap_or_default(),
        _ => "",
    }
}
