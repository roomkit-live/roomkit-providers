//! What a room's event is sent to Discord as: Python's `_messages_of`,
//! then the body discord.py writes of each `channel.send(**kwargs)`.

use roomkit_core::model::{EventContent, MediaContent, RichContent};
use serde_json::{Map, Value, json};

use crate::json::python_compact;

/// The most characters Discord takes in a message's content.
const CONTENT_LIMIT: usize = 2000;

/// What ends a cut caption (RFC §6.6): three ASCII dots.
const CUT_MARKER: &str = "...";

/// What a message holds before it is written: an embed, a text, a file.
#[derive(Debug, Default)]
pub(crate) struct Draft {
    /// The embed of a rich message.
    embed: Option<Value>,
    /// The text; `None` is written `null`.
    content: Option<String>,
    /// The file a `data:` URI decodes to.
    file: Option<File>,
}

/// A file a message uploads.
#[derive(Debug)]
pub(crate) struct File {
    /// Its name.
    pub(crate) filename: String,
    /// Its bytes.
    pub(crate) data: Vec<u8>,
}

/// The body of a message's request.
#[derive(Debug)]
pub(crate) enum Body {
    /// A JSON document, as written.
    Json(String),
    /// A multipart form: the document as its `payload_json` part, then the
    /// file as `files[0]`.
    Multipart {
        /// The document, as written.
        payload_json: String,
        /// The file.
        file: File,
    },
}

impl Draft {
    /// The messages `content` is sent as, in order: Python's
    /// `_messages_of`. A composite's parts one by one, a composite's own
    /// included; none for a content that carries nothing Discord takes,
    /// which a send answers with `empty_message`.
    pub(crate) fn all_of(content: &EventContent) -> Vec<Self> {
        if let EventContent::Composite(composite) = content {
            return composite.parts().iter().flat_map(Self::all_of).collect();
        }
        if let EventContent::Rich(rich) = content {
            return vec![Self::embedding(rich)];
        }
        if let EventContent::Media(media) = content {
            return vec![Self::media(media)];
        }
        let text = text_of(content);
        if text.is_empty() {
            return Vec::new();
        }
        vec![Self {
            content: Some(text.to_owned()),
            ..Self::default()
        }]
    }

    /// A rich message, as an embed whose description is its plain text, or
    /// else its body: Python's `discord.Embed(description=...)`, which
    /// writes no empty description.
    fn embedding(rich: &RichContent) -> Self {
        let plain = rich.plain_text.as_deref().filter(|plain| !plain.is_empty());
        let description = plain.unwrap_or(&rich.body);
        let mut embed = Map::new();
        embed.insert("flags".to_owned(), Value::from(0));
        embed.insert("type".to_owned(), Value::from("rich"));
        if !description.is_empty() {
            embed.insert("description".to_owned(), Value::from(description));
        }
        Self {
            embed: Some(Value::Object(embed)),
            ..Self::default()
        }
    }

    /// A media: a `data:` URI uploaded as a file, its caption as the text;
    /// any other URL in the text, after the caption cut to what the URL
    /// leaves ([`fitted_caption`]), which Discord embeds itself. A `data:`
    /// URI that does not decode is sent as a URL is, as Python's
    /// `_media_kwargs` sends it: a send refuses one before
    /// ([`undecodable`]).
    fn media(media: &MediaContent) -> Self {
        let caption = media
            .caption
            .as_deref()
            .filter(|caption| !caption.is_empty());
        if let Some(file) = file_of(media) {
            return Self {
                content: caption.map(str::to_owned),
                file: Some(file),
                ..Self::default()
            };
        }
        let fitted = caption.map(|caption| fitted_caption(caption, &media.url));
        let content = match fitted.filter(|caption| !caption.is_empty()) {
            Some(caption) => format!("{caption}\n{}", media.url),
            None => media.url.clone(),
        };
        Self {
            content: Some(content),
            ..Self::default()
        }
    }

    /// The body discord.py writes of the message, with `reference`, the
    /// message it answers, and `nonce`: its members in discord.py's order,
    /// and a file's name among its `attachments`.
    pub(crate) fn body(self, reference: Option<Value>, nonce: &str) -> Body {
        let mut members = Map::new();
        if let Some(embed) = self.embed {
            members.insert("embeds".to_owned(), Value::Array(vec![embed]));
        }
        members.insert(
            "content".to_owned(),
            self.content.map_or(Value::Null, Value::from),
        );
        members.insert("components".to_owned(), json!([]));
        members.insert("nonce".to_owned(), Value::from(nonce));
        members.insert("enforce_nonce".to_owned(), Value::Bool(true));
        if let Some(reference) = reference {
            members.insert("message_reference".to_owned(), reference);
        }
        members.insert("tts".to_owned(), Value::Bool(false));
        let Some(file) = self.file else {
            return Body::Json(python_compact(&Value::Object(members)));
        };
        let attachment = json!({"id": 0, "filename": file.filename});
        members.insert("attachments".to_owned(), Value::Array(vec![attachment]));
        let payload_json = python_compact(&Value::Object(members));
        Body::Multipart { payload_json, file }
    }
}

/// The text a transport sends of `content`: the body of a text, a rich, a
/// system or a template message, else nothing (Python's
/// `extract_event_text`).
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the content is non-exhaustive: one of no body, now or added later, sends nothing, \
              as Python's reads no body"
)]
fn text_of(content: &EventContent) -> &str {
    match content {
        EventContent::Text(text) => &text.body,
        EventContent::Rich(rich) => &rich.body,
        EventContent::System(system) => &system.body,
        EventContent::Template(template) => template.body.as_deref().unwrap_or_default(),
        _ => "",
    }
}

/// The media `content` sends: itself, or a composite's, its own
/// composites' included (Python's `_media_in`).
pub(crate) fn media_in(content: &EventContent) -> Vec<&MediaContent> {
    if let EventContent::Composite(composite) = content {
        return composite.parts().iter().flat_map(media_in).collect();
    }
    if let EventContent::Media(media) = content {
        return vec![media];
    }
    Vec::new()
}

/// Whether `media` is sent by a `data:` URI that does not decode, which a
/// send refuses with `invalid_media` before any request (Python's
/// `_undecodable_media`).
pub(crate) fn undecodable(media: &MediaContent) -> bool {
    let uri = media.url.strip_prefix("data:");
    uri.is_some_and(|uri| python_b64decode(payload_of(uri)).is_none())
}

/// Whether `media` is sent by a URL that alone passes the characters a
/// message's content takes, which a send refuses with `media_url_too_long`
/// before any request (Python's `_url_past_content`); a `data:` URI is
/// uploaded.
pub(crate) fn url_past_content(media: &MediaContent) -> bool {
    !media.url.starts_with("data:") && media.url.chars().count() > CONTENT_LIMIT
}

/// `caption` cut by RFC §6.6's rule to what `url` and the newline before it
/// leave of a message's content, empty where they leave nothing: Python's
/// `_fitted_caption`. Characters are Unicode code points, as Python counts
/// them.
fn fitted_caption(caption: &str, url: &str) -> String {
    let taken = url.chars().count().saturating_add(1);
    cut(caption, CONTENT_LIMIT.saturating_sub(taken))
}

/// `text` cut to `limit` code points (Python's `_cut`): whole where it
/// fits, else ending with [`CUT_MARKER`] within the limit, without it
/// below four code points.
fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    match limit.checked_sub(CUT_MARKER.len()) {
        Some(kept) if kept > 0 => text.chars().take(kept).collect::<String>() + CUT_MARKER,
        _ => text.chars().take(limit).collect(),
    }
}

/// The payload of a `data:` URI past `data:`, `uri`: what follows its first
/// comma, nothing where it has none (Python's `uri.partition(",")`).
fn payload_of(uri: &str) -> &str {
    uri.split_once(',').map_or("", |(_, payload)| payload)
}

/// The file a `data:` URI decodes to: its bytes, under the media's file
/// name, else `attachment.<subtype>` of the URI's media type (`bin` for a
/// type with no subtype). `None` for a URL that is no `data:` URI, and for
/// a payload Python's `base64.b64decode` refuses (Python's
/// `_decode_data_uri`).
fn file_of(media: &MediaContent) -> Option<File> {
    let uri = media.url.strip_prefix("data:")?;
    let header = uri.split_once(',').map_or(uri, |(header, _)| header);
    let data = python_b64decode(payload_of(uri))?;
    let named = media.filename.as_deref().filter(|name| !name.is_empty());
    let filename = named.map_or_else(|| default_filename(header), str::to_owned);
    Some(File { filename, data })
}

/// The name of a file whose URI's header, past `data:`, is `header`:
/// Python's `_default_filename`.
fn default_filename(header: &str) -> String {
    let mime = header.split(';').next().unwrap_or_default();
    let subtype = mime.split_once('/').map_or("bin", |(_, subtype)| subtype);
    format!("attachment.{subtype}")
}

/// The bytes Python's `base64.b64decode(text)` reads: what is not of the
/// alphabet is skipped, decoding stops at the padding that ends a group,
/// and a group left unfinished is refused (`binascii.a2b_base64` out of
/// its strict mode). `None` where Python raises: a text past ASCII, or an
/// unfinished group.
fn python_b64decode(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() {
        return None;
    }
    let mut decoded = Vec::with_capacity(text.len() / 4 * 3);
    let (mut quad, mut left, mut pads) = (0_u8, 0_u8, 0_u8);
    for byte in text.bytes() {
        if byte == b'=' {
            if quad >= 2 {
                pads += 1;
                if quad + pads >= 4 {
                    return Some(decoded);
                }
            }
            continue;
        }
        let Some(value) = sextet(byte) else {
            continue;
        };
        pads = 0;
        match quad {
            0 => left = value,
            1 => {
                decoded.push((left << 2) | (value >> 4));
                left = value & 0x0f;
            }
            2 => {
                decoded.push((left << 4) | (value >> 2));
                left = value & 0x03;
            }
            _ => {
                decoded.push((left << 6) | value);
                left = 0;
            }
        }
        quad = (quad + 1) % 4;
    }
    (quad == 0).then_some(decoded)
}

/// The six bits a sign of the base64 alphabet stands for.
fn sextet(sign: u8) -> Option<u8> {
    match sign {
        b'A'..=b'Z' => Some(sign - b'A'),
        b'a'..=b'z' => Some(sign - b'a' + 26),
        b'0'..=b'9' => Some(sign - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use roomkit_core::model::{CompositeContent, EventContent, MediaContent, TextContent};

    use super::{default_filename, media_in, python_b64decode, undecodable};

    // What Python's `base64.b64decode` gives of each, or `None` where it
    // raises `binascii.Error`.
    #[test]
    fn base64_is_read_as_python_reads_it() {
        let read: [(&str, Option<&[u8]>); 9] = [
            ("aGk=", Some(b"hi")),
            ("aGk", None),
            ("abc", None),
            ("a", None),
            ("aG k=", Some(b"hi")),
            ("aGk=trailing", Some(b"hi")),
            ("aGVsbG8", None),
            ("", Some(b"")),
            ("a=b=c=d", Some(b"i\xb7")),
        ];
        for (text, bytes) in read {
            assert_eq!(python_b64decode(text).as_deref(), bytes, "{text:?}");
        }
        assert_eq!(python_b64decode("\u{e9}"), None);
    }

    // Python's `_undecodable_media`: a media whose `data:` URI's payload
    // `base64.b64decode` refuses; a URI of no comma holds an empty payload,
    // which decodes.
    #[test]
    fn a_data_uri_that_does_not_decode_is_told_apart() {
        for (url, refused) in [
            ("data:image/png;base64,abc", true),
            ("data:image/png;base64,aGk=\u{e9}", true),
            ("data:image/png;base64,aGk=", false),
            ("data:image/png;base64", false),
            ("https://cdn.example.com/abc", false),
        ] {
            let media = MediaContent::new(url, "image/png").unwrap();
            assert_eq!(undecodable(&media), refused, "{url}");
        }
    }

    // Python's `_media_in`: a media, or a composite's, its own composites'
    // included, in order; a text sends none.
    #[test]
    fn the_media_a_content_sends_are_its_own_or_its_parts() {
        let media = |url: &str| EventContent::Media(MediaContent::new(url, "image/png").unwrap());
        let text = || EventContent::Text(TextContent::new("data:,abc"));
        let nested = CompositeContent::new(vec![text(), media("https://b.example/b.png")]);
        let composite = CompositeContent::new(vec![
            media("https://a.example/a.png"),
            text(),
            EventContent::Composite(nested.unwrap()),
        ]);
        let urls = |content: &EventContent| -> Vec<String> {
            media_in(content)
                .iter()
                .map(|media| media.url.clone())
                .collect()
        };
        assert_eq!(
            urls(&EventContent::Composite(composite.unwrap())),
            ["https://a.example/a.png", "https://b.example/b.png"]
        );
        assert_eq!(
            urls(&media("https://a.example/a.png")),
            ["https://a.example/a.png"]
        );
        assert_eq!(urls(&text()), Vec::<String>::new());
    }

    #[test]
    fn a_file_is_named_by_its_type() {
        assert_eq!(default_filename("image/png;base64"), "attachment.png");
        assert_eq!(default_filename(";base64"), "attachment.bin");
        assert_eq!(
            default_filename("image/svg+xml;base64"),
            "attachment.svg+xml"
        );
    }
}
