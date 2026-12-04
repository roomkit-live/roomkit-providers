//! What an event is sent as: Python's `_messages_of`. A Send API message
//! carries a text or an attachment, never both, so an event is one message
//! or several, in order: a text; a media as an attachment of the type its
//! MIME type names, its caption the text after it; a composite part by
//! part. A media linked by URL is fetched by Meta; a `data:` URI's bytes
//! are uploaded with the message, as the form's `filedata`. A media Meta
//! cannot be sent, a reference (RFC §6.4) among them, fails the whole event
//! before any message is sent.

use std::fmt::Write as _;

use roomkit_ai::image::{ParseDataUriOptions, parse_data_uri};
use roomkit_core::model::{EventContent, MediaContent};
use serde_json::{Value, json};

/// One Send API message: Python's `_Message`.
pub(crate) struct Message {
    /// The message's `message` object.
    pub(crate) message: Value,
    /// For a `data:` URI, the file uploaded with the message.
    pub(crate) upload: Option<Upload>,
}

/// The file a message uploads as its form's `filedata`.
pub(crate) struct Upload {
    /// The file's name: the media's, or `attachment.<subtype>`.
    pub(crate) name: String,
    /// The bytes the `data:` URI holds.
    pub(crate) data: Vec<u8>,
    /// The media type the `data:` URI names, the media's where it names
    /// none.
    pub(crate) mime_type: String,
}

/// A media Meta cannot be sent: Python's `ValueError`, which the send
/// answers with `invalid_media`, before any request. A reference (RFC
/// §6.4), which Meta cannot fetch; a `data:` URI that does not decode; a
/// media type to upload that holds a control character.
pub(crate) struct Unsendable;

/// The messages `content` is sent as, in order: none for a content with
/// nothing to send.
///
/// # Errors
///
/// [`Unsendable`] for a media, alone or among a composite's parts, that
/// Meta cannot be sent.
pub(crate) fn messages_of(content: &EventContent) -> Result<Vec<Message>, Unsendable> {
    if let EventContent::Composite(composite) = content {
        let mut messages = Vec::new();
        for part in composite.parts() {
            messages.extend(messages_of(part)?);
        }
        return Ok(messages);
    }
    if let EventContent::Media(media) = content {
        let mut messages = vec![attachment_of(media)?];
        let caption = media
            .caption
            .as_deref()
            .filter(|caption| !caption.is_empty());
        messages.extend(caption.map(text_message));
        return Ok(messages);
    }
    let body = body_of(content);
    Ok(if body.is_empty() {
        Vec::new()
    } else {
        vec![text_message(body)]
    })
}

/// `media` as an attachment: linked by its URL, or its `data:` URI's bytes
/// uploaded, under the name it has or `attachment.<subtype>`.
fn attachment_of(media: &MediaContent) -> Result<Message, Unsendable> {
    let kind = kind_of(&media.mime_type);
    if is_link(&media.url) {
        let message = json!({"attachment": {"type": kind, "payload": {"url": media.url}}});
        return Ok(Message {
            message,
            upload: None,
        });
    }
    // Any other URL is a `data:` URI or a reference, which parse_data_uri
    // refuses.
    let options = ParseDataUriOptions {
        fallback_mime: Some(media.mime_type.clone()),
    };
    let (mime_type, data) = parse_data_uri(&media.url, options).map_err(|_| Unsendable)?;
    if mime_type.chars().any(header_control) {
        return Err(Unsendable);
    }
    let name = media
        .filename
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| default_name(&mime_type));
    Ok(Message {
        message: json!({"attachment": {"type": kind, "payload": {}}}),
        upload: Some(Upload {
            name,
            data,
            mime_type,
        }),
    })
}

/// Whether `url` is a link Meta fetches, `http` or `https` whatever the
/// case of its scheme: Python's `is_link`.
fn is_link(url: &str) -> bool {
    ["http://", "https://"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
    })
}

/// A character no form part's header can hold, as Python's client refuses
/// it: a control character but a tab.
fn header_control(character: char) -> bool {
    character.is_ascii_control() && character != '\t'
}

/// The attachment type `mime_type` names: its top-level type where it is
/// `image`, `video` or `audio` (Python's `split("/", 1)[0].strip().lower()`),
/// else `file`.
fn kind_of(mime_type: &str) -> &'static str {
    let top = mime_type.split('/').next().unwrap_or_default();
    match python_strip(top).to_lowercase().as_str() {
        "image" => "image",
        "video" => "video",
        "audio" => "audio",
        _ => "file",
    }
}

/// The name an upload has where its media names none:
/// `attachment.<subtype>`, `attachment.bin` for a type that names no
/// subtype.
fn default_name(mime_type: &str) -> String {
    let subtype = mime_type.split_once('/').map(|(_, subtype)| subtype);
    let subtype = subtype.filter(|subtype| !subtype.is_empty());
    format!("attachment.{}", subtype.unwrap_or("bin"))
}

/// A text message.
fn text_message(text: &str) -> Message {
    Message {
        message: json!({ "text": text }),
        upload: None,
    }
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

/// `text` as Python's `str.strip()` takes it: without the white space at its
/// ends, the four separators of the C0 controls among it.
fn python_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// `value` as Python's `json.dumps(value)` writes it, with its defaults:
/// `", "` and `": "` between members, every character that is no printable
/// ASCII escaped (`\uXXXX`, in lower case, a pair of surrogates past the
/// first plane). A form's fields are these texts. Only objects, arrays and
/// texts are written so; the forms hold nothing else.
pub(crate) fn python_json(value: &Value) -> String {
    let mut written = String::new();
    write_value(value, &mut written);
    written
}

fn write_value(value: &Value, written: &mut String) {
    match value {
        Value::String(text) => write_text(text, written),
        Value::Array(items) => {
            written.push('[');
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    written.push_str(", ");
                }
                write_value(item, written);
            }
            written.push(']');
        }
        Value::Object(members) => {
            written.push('{');
            for (at, (name, member)) in members.iter().enumerate() {
                if at > 0 {
                    written.push_str(", ");
                }
                write_text(name, written);
                written.push_str(": ");
                write_value(member, written);
            }
            written.push('}');
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => written.push_str(&value.to_string()),
    }
}

/// A JSON string as Python's `ensure_ascii` writes it: what is not a
/// printable ASCII character (` ` to `~`) escaped.
fn write_text(text: &str, written: &mut String) {
    written.push('"');
    for character in text.chars() {
        match character {
            '"' => written.push_str("\\\""),
            '\\' => written.push_str("\\\\"),
            '\n' => written.push_str("\\n"),
            '\r' => written.push_str("\\r"),
            '\t' => written.push_str("\\t"),
            '\u{8}' => written.push_str("\\b"),
            '\u{c}' => written.push_str("\\f"),
            ' '..='~' => written.push(character),
            _ => {
                let mut units = [0_u16; 2];
                for unit in character.encode_utf16(&mut units) {
                    let _written = write!(written, "\\u{unit:04x}");
                }
            }
        }
    }
    written.push('"');
}
