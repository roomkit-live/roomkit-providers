//! What a room's event is sent to Discord as: Python's `_messages_of`,
//! then the body discord.py writes of each `channel.send(**kwargs)`.

use roomkit_ai::image::{ParseDataUriOptions, parse_data_uri};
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
    media.url.starts_with("data:") && data_uri_bytes(&media.url).is_none()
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

/// The bytes of the `data:` URI `url`, read as every provider reads one
/// (`parse_data_uri`), `None` where it does not read (Python's
/// `_data_uri_bytes`).
fn data_uri_bytes(url: &str) -> Option<Vec<u8>> {
    let (_, data) = parse_data_uri(url, ParseDataUriOptions::default()).ok()?;
    Some(data)
}

/// The file a `data:` URI decodes to: its bytes, under the media's file
/// name as discord.py names it ([`spoiler_named`]), else
/// [`default_filename`]. `None` for a URL that is no `data:` URI, and for
/// one that does not read (Python's `_decode_data_uri`).
fn file_of(media: &MediaContent) -> Option<File> {
    let uri = media.url.strip_prefix("data:")?;
    let header = uri.split_once(',').map_or(uri, |(header, _)| header);
    let data = data_uri_bytes(&media.url)?;
    let named = media.filename.as_deref().filter(|name| !name.is_empty());
    let filename = named.map_or_else(|| default_filename(header, &media.mime_type), spoiler_named);
    Some(File { filename, data })
}

/// `name` as discord.py's `File` names a file it is given with no spoiler
/// flag, as Python's provider gives it: every `SPOILER_` it opens with
/// taken off, then one written back where there was any. The message's
/// attachment and its file part both carry it: `SPOILER_SPOILER_a.png` is
/// sent as `SPOILER_a.png`.
fn spoiler_named(name: &str) -> String {
    const SPOILER: &str = "SPOILER_";
    let mut bare = name;
    while let Some(rest) = bare.strip_prefix(SPOILER) {
        bare = rest;
    }
    if bare.len() == name.len() {
        name.to_owned()
    } else {
        format!("{SPOILER}{bare}")
    }
}

/// The name of a file whose URI's header, past `data:`, is `header`, sent
/// as a media of `mime_type`: `attachment.<subtype>` of the media type
/// Python's `parse_data_uri` reads, the URI's own, else `mime_type`, else
/// `image/png`; `bin` for a type with no subtype (RMK-2419).
fn default_filename(header: &str, mime_type: &str) -> String {
    let own = header.split(';').next().unwrap_or_default();
    let mime = [own, mime_type]
        .into_iter()
        .find(|kind| !kind.is_empty())
        .unwrap_or("image/png");
    let subtype = mime.split_once('/').map_or("", |(_, subtype)| subtype);
    let subtype = if subtype.is_empty() { "bin" } else { subtype };
    format!("attachment.{subtype}")
}

#[cfg(test)]
mod tests {
    use roomkit_core::model::{CompositeContent, EventContent, MediaContent, TextContent};

    use super::{default_filename, file_of, media_in, undecodable};

    // Python's `_undecodable_media`: a media whose `data:` URI
    // `parse_data_uri` refuses. Its missing padding is repaired; a sign
    // outside the alphabet, a padding within, no payload are refused.
    #[test]
    fn a_data_uri_that_does_not_decode_is_told_apart() {
        for (url, refused) in [
            ("data:image/png;base64,abc", false),
            ("data:image/png;base64,aGk=", false),
            ("data:image/png;base64,aG\nk=", false),
            ("data:image/png;base64,aGk=\u{e9}", true),
            ("data:image/png;base64,QUJD!!MTIz", true),
            ("data:image/png;base64,QU=JD", true),
            ("data:image/png;base64,QUJDM", true),
            ("data:image/png;base64,", true),
            ("data:image/png;base64", true),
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
        let named = |header, mime_type| default_filename(header, mime_type);
        // The URI's own type, before the media's.
        assert_eq!(named("image/png;base64", "image/jpeg"), "attachment.png");
        assert_eq!(named("image/svg+xml;base64", ""), "attachment.svg+xml");
        // The media's type, where the URI declares none.
        assert_eq!(named(";base64", "application/pdf"), "attachment.pdf");
        assert_eq!(named("", "image/jpeg"), "attachment.jpeg");
        // Neither: Python's parse_data_uri reads image/png.
        assert_eq!(named(";base64", ""), "attachment.png");
        // A type without a subtype.
        assert_eq!(named("image/;base64", ""), "attachment.bin");
        assert_eq!(named(";base64", "text"), "attachment.bin");
    }

    // discord.py's `File`, given a name and no spoiler flag: every leading
    // `SPOILER_` taken off, then one written back where there was any. A
    // `SPOILER_` elsewhere, or in another case, is part of the name.
    #[test]
    fn a_spoiler_s_file_is_named_as_discord_py_names_it() {
        for (given, named) in [
            ("a.png", "a.png"),
            ("SPOILER_a.png", "SPOILER_a.png"),
            ("SPOILER_SPOILER_a.png", "SPOILER_a.png"),
            ("SPOILER_SPOILER_SPOILER_a.png", "SPOILER_a.png"),
            ("SPOILER_SPOILER_", "SPOILER_"),
            ("SPOILER__a.png", "SPOILER__a.png"),
            ("spoiler_a.png", "spoiler_a.png"),
            ("xSPOILER_a.png", "xSPOILER_a.png"),
        ] {
            let mut media = MediaContent::new("data:image/png;base64,eA==", "image/png").unwrap();
            media.filename = Some(given.to_owned());
            assert_eq!(file_of(&media).unwrap().filename, named, "{given}");
        }
    }
}
