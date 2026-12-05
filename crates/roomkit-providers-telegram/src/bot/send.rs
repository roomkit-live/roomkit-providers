//! How the Telegram Bot provider sends a room's event: Python's
//! `TelegramBotProvider.send` and the methods it sends each part with.
//!
//! The translation is Python's: a text's Markdown rendered as Telegram
//! shows it and split under its limit, each long code block sent as a
//! document (`crate::render`), or first as Bot API 10.1 Rich Messages
//! where the configuration asks for `rich_messages`; a rich content's
//! buttons as an inline keyboard; a media sent by the method its MIME type
//! calls for; a location, a video, an audio by theirs; a composite part by
//! part, in order. A media linked by an http(s) URL is fetched by Telegram;
//! a `data:` URI's bytes are uploaded with the message (`crate::upload`).

use roomkit_core::model::{
    EventContent, LocationContent, Metadata, ProviderResult, RichContent, RoomEvent,
};
use roomkit_providers_client::delivery;
use roomkit_providers_client::multipart::Part;
use serde_json::{Value, json};

use super::TelegramBot;
use crate::api::set;
use crate::mime;
use crate::render::{self, MessageEntity, Piece};
use crate::upload::{self, Unsendable, Upload};

impl TelegramBot {
    /// Python's `send`: `event` sent to `to` as one message or several, in
    /// order: a composite part by part, each as that part alone is sent; a
    /// long text split.
    ///
    /// Once one message went out, a failure is final and names the messages
    /// sent ([`delivery::partly_sent`]), as a retry would send them again.
    /// A success names the first message and lists every one
    /// ([`delivery::fully_sent`]). Nothing to send is refused with
    /// `empty_message`, and a media Telegram cannot be sent
    /// ([`upload::upload_of`]), a reference among them, with
    /// `invalid_media`, before any message. An edit or a delete changes
    /// the messages it names (`super::change`).
    pub(super) async fn sent(&self, event: &RoomEvent, to: &str) -> ProviderResult {
        if let EventContent::Edit(edit) = &event.content {
            return self.edited(to, edit).await;
        }
        if let EventContent::Delete(delete) = &event.content {
            return self.deleted(to, delete).await;
        }
        let parts: Vec<&EventContent> = parts_of(&event.content)
            .into_iter()
            .filter(|part| has_content(part))
            .collect();
        if parts.is_empty() {
            return delivery::final_refusal("empty_message");
        }
        let uploads: Result<Vec<_>, Unsendable> =
            parts.iter().map(|part| upload_of(part)).collect();
        let Ok(uploads) = uploads else {
            return delivery::final_refusal("invalid_media");
        };
        let mut sent = Vec::new();
        for (part, upload) in parts.into_iter().zip(uploads) {
            if let Some(failure) = self.send_part(to, part, upload, &mut sent).await {
                return delivery::partly_sent(failure, &sent);
            }
        }
        delivery::fully_sent(&sent)
    }

    /// Python's `_send_part`: `content`, one part of an event, sent as that
    /// part alone is, a media with `upload`, its file, where it has one;
    /// each message that goes out pushed to `sent`. The failure, or `None`.
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the content is non-exhaustive: any other, now or added later, is sent as its \
                  text, as Python sends it"
    )]
    async fn send_part(
        &self,
        to: &str,
        content: &EventContent,
        upload: Option<Upload>,
        sent: &mut Vec<ProviderResult>,
    ) -> Option<ProviderResult> {
        let result = if let Some(file) = FileMedia::of(content) {
            self.send_file(to, &file, upload).await
        } else {
            match content {
                EventContent::Location(location) => self.send_location(to, location).await,
                EventContent::Rich(rich) => self.send_rich(to, rich).await,
                other => return self.send_markdown(to, body_of(other), sent).await,
            }
        };
        kept(result, sent)
    }

    /// Python's `_send_location`.
    async fn send_location(&self, to: &str, location: &LocationContent) -> ProviderResult {
        let payload = json!({
            "chat_id": to,
            "latitude": location.latitude.degrees(),
            "longitude": location.longitude.degrees(),
        });
        self.api_call("sendLocation", payload).await
    }

    /// Python's `_send_file`: a media by the method its kind calls for, its
    /// link for Telegram to fetch, or `upload`, its `data:` URI's file,
    /// uploaded as the file of the method's field in a multipart request; a
    /// picture's or a document's caption with it.
    async fn send_file(
        &self,
        to: &str,
        file: &FileMedia<'_>,
        upload: Option<Upload>,
    ) -> ProviderResult {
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
        let (rendered, entities) = render::convert(rich_text(rich));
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

    /// Python's `_send_markdown`: the text, never empty, rendered and sent
    /// in the messages it splits in, each that goes out pushed to `sent`;
    /// the text as it stands where it renders to nothing. With
    /// `rich_messages`, sent as Rich Messages first where that goes. The
    /// failure, or `None`.
    async fn send_markdown(
        &self,
        to: &str,
        text: &str,
        sent: &mut Vec<ProviderResult>,
    ) -> Option<ProviderResult> {
        if self.config.rich_messages
            && let Some(rich) = self.send_rich_messages(to, text, sent).await
        {
            return (!rich.success).then_some(rich);
        }
        let pieces = render::telegramify(text);
        if pieces.is_empty() {
            return kept(self.send_message(to, text).await, sent);
        }
        for piece in pieces {
            let failure = kept(self.send_piece(to, piece).await, sent);
            if failure.is_some() {
                return failure;
            }
        }
        None
    }

    /// Python's `_send_rich_message`: the text sent as the Rich Messages it
    /// converts to (`sendRichMessage`), each that goes out pushed to
    /// `sent`: a success once every one went out.
    /// `None`, for the text to be sent with entities, where it converts to
    /// none or fails to, or where its first send is refused with an HTTP
    /// status ([`was_refused`]). Any other failure is the result: of the
    /// first send, one that may have delivered it (a timeout, a lost
    /// connection, an answer the provider cannot read); of a later one,
    /// any. So neither the fallback nor a retry sends a message twice.
    async fn send_rich_messages(
        &self,
        to: &str,
        text: &str,
        sent: &mut Vec<ProviderResult>,
    ) -> Option<ProviderResult> {
        let messages = render::telegramify_rich(text).ok()?;
        if messages.is_empty() {
            return None;
        }
        for (index, html) in messages.iter().enumerate() {
            let payload = json!({"chat_id": to, "rich_message": {"html": html}});
            let result = self.api_call("sendRichMessage", payload).await;
            if !result.success {
                return (index > 0 || !was_refused(&result)).then_some(result);
            }
            sent.push(result);
        }
        Some(ProviderResult::new(true))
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

/// Python's `_parts_of`: the contents `content` is sent as, in order:
/// itself, or a composite's parts, its own composites' included.
fn parts_of(content: &EventContent) -> Vec<&EventContent> {
    if let EventContent::Composite(composite) = content {
        composite.parts().iter().flat_map(parts_of).collect()
    } else {
        vec![content]
    }
}

/// Python's `_has_content`: whether `content` sends a message: a media, a
/// place, or a text.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the content is non-exhaustive: any other, now or added later, sends its text, as \
              Python's does"
)]
fn has_content(content: &EventContent) -> bool {
    match content {
        EventContent::Location(_)
        | EventContent::Video(_)
        | EventContent::Audio(_)
        | EventContent::Media(_) => true,
        EventContent::Rich(rich) => !rich_text(rich).is_empty(),
        other => !body_of(other).is_empty(),
    }
}

/// Python's `_upload_of`: the file `content` is uploaded as, `None` for a
/// content that is no media or a media Telegram fetches by its link.
fn upload_of(content: &EventContent) -> Result<Option<Upload>, Unsendable> {
    FileMedia::of(content).map_or(Ok(None), |file| {
        upload::upload_of(file.url, file.mime_type, file.filename)
    })
}

/// Python's `_was_refused`: whether a failed call was refused with an HTTP
/// status, by Telegram (`telegram_<code>`) or a server in front of it
/// (`http_<status>`), unlike a timeout, a lost connection or an answer the
/// provider cannot read, any of which may have delivered it.
fn was_refused(result: &ProviderResult) -> bool {
    let error = result.error.as_deref().unwrap_or_default();
    error.starts_with("telegram_") || error.starts_with("http_")
}

/// Python's `_kept`: `result`'s failure, or `None` once it is pushed to
/// `sent`.
fn kept(result: ProviderResult, sent: &mut Vec<ProviderResult>) -> Option<ProviderResult> {
    if result.success {
        sent.push(result);
        None
    } else {
        Some(result)
    }
}

/// The text a rich content is sent as: its plain text, else its body.
fn rich_text(rich: &RichContent) -> &str {
    rich.plain_text
        .as_deref()
        .filter(|plain| !plain.is_empty())
        .unwrap_or(&rich.body)
}

/// The entities as the Bot API takes them.
pub(super) fn entities_json(entities: &[MessageEntity]) -> Value {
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
