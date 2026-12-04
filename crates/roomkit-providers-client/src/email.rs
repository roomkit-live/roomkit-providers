//! How an email provider writes a room event: one email, its plain-text
//! body, its HTML body and the files it carries, every part of a composite
//! in its place, in order. Python's `roomkit.providers.email._render`.
//!
//! A media given by an http(s) link is written in the bodies, never
//! fetched: its URL in the plain text, a picture shown by it in the HTML
//! (`<img src>`), another file linked (`<a href>`). A `data:` URI is decoded
//! and its bytes attached; a picture among them is shown in the HTML where
//! it sits, by its `cid:`, when the provider can place a file inline.

use roomkit_ai::image::{ParseDataUriOptions, parse_data_uri};
use roomkit_core::model::{EventContent, MediaContent, RichContent};

/// A file an email carries: a `data:` URI's bytes, attached under
/// `filename` and `mime_type`. `content_id` names a picture the HTML body
/// shows by `cid:`; `None` is a file attached only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmailFile {
    /// The name the file is attached under.
    pub filename: String,
    /// The media type the file is attached as.
    pub mime_type: String,
    /// The file's bytes.
    pub data: Vec<u8>,
    /// The id the HTML body shows the file by, for a picture placed inline.
    pub content_id: Option<String>,
}

/// What an email carries: an empty body is one not sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Email {
    /// The plain-text body.
    pub text: String,
    /// The HTML body.
    pub html: String,
    /// The files, in the order of the parts that hold them.
    pub files: Vec<EmailFile>,
}

/// A media no email can carry: a reference (RFC §6.4), which only the
/// application resolves, or a `data:` URI that does not decode; until the
/// roomkit-rs pin moves (RMK-2458), also one not marked base64.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uncarried;

/// `content` written as one email, its parts in order: Python's
/// `render_email`.
///
/// A text, a system message or a template is a line of the plain text and
/// a paragraph of the HTML; a rich text is its body in the HTML, as it is
/// sent alone, and its `plain_text`, when it gives one, its line of the
/// plain text, the HTML's alternative (none is derived from its HTML); a
/// media is written as the module says, after its caption. A
/// composite's parts are written in order, its own composites' included,
/// one line or one HTML block each. The HTML body is written only when a
/// part needs it (a rich text, a link, a picture shown inline). With
/// `inline_pictures` false, a `data:` picture is attached as any other
/// file.
///
/// # Errors
///
/// [`Uncarried`] for a media no email can carry.
pub fn email_of(content: &EventContent, inline_pictures: bool) -> Result<Email, Uncarried> {
    let mut writer = Writer {
        inline_pictures,
        ..Writer::default()
    };
    writer.write(content)?;
    Ok(writer.email())
}

/// The bodies and the files of one email, written part by part.
#[derive(Default)]
struct Writer {
    inline_pictures: bool,
    text: Vec<String>,
    html: Vec<String>,
    files: Vec<EmailFile>,
    html_needed: bool,
}

impl Writer {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the content is non-exhaustive: a kind with no text, now or added later, is \
                  left out, as Python leaves out what it does not write"
    )]
    fn write(&mut self, content: &EventContent) -> Result<(), Uncarried> {
        match content {
            EventContent::Composite(composite) => {
                for part in composite.parts() {
                    self.write(part)?;
                }
            }
            EventContent::Media(media) => self.media(media)?,
            EventContent::Rich(rich) => self.rich(rich),
            EventContent::Text(text) => self.textual(&text.body),
            EventContent::System(system) => self.textual(&system.body),
            EventContent::Template(template) => {
                self.textual(template.body.as_deref().unwrap_or_default());
            }
            _ => {}
        }
        Ok(())
    }

    fn email(self) -> Email {
        Email {
            text: self.text.join("\n"),
            html: if self.html_needed {
                self.html.join("\n")
            } else {
                String::new()
            },
            files: self.files,
        }
    }

    /// A text's body, a line of the text and a paragraph of the HTML; an
    /// empty one is left out.
    fn textual(&mut self, body: &str) {
        if !body.is_empty() {
            self.text.push(body.to_owned());
            self.html.push(format!("<p>{}</p>", escaped(body)));
        }
    }

    /// A rich text's `plain_text`, when it gives one, a line of the text,
    /// and its body a block of the HTML; an empty one is left out.
    fn rich(&mut self, rich: &RichContent) {
        if let Some(plain) = rich.plain_text.as_deref().filter(|plain| !plain.is_empty()) {
            self.text.push(plain.to_owned());
        }
        if !rich.body.is_empty() {
            self.html.push(rich.body.clone());
            self.html_needed = true;
        }
    }

    fn media(&mut self, media: &MediaContent) -> Result<(), Uncarried> {
        if is_link(&media.url) {
            self.linked(media);
            return Ok(());
        }
        // The pinned parse_data_uri reads every payload as base64, where
        // Python reads one not marked so as percent-encoded text: such a URI
        // is refused rather than sent as the wrong bytes (RMK-2458).
        if !is_base64(&media.url) {
            return Err(Uncarried);
        }
        // parse_data_uri refuses a reference as well as a corrupt URI.
        let options = ParseDataUriOptions {
            fallback_mime: Some(media.mime_type.clone()),
        };
        let (mime_type, data) = parse_data_uri(&media.url, options).map_err(|_| Uncarried)?;
        self.attached(media, mime_type, data);
        Ok(())
    }

    fn linked(&mut self, media: &MediaContent) {
        let url = escape(&media.url);
        let name = non_empty(media.filename.as_deref());
        let shown = if is_picture(&media.mime_type) {
            format!(
                r#"<img src="{url}" alt="{}">"#,
                escape(name.unwrap_or_default())
            )
        } else {
            format!(
                r#"<a href="{url}">{}</a>"#,
                escape(name.unwrap_or(&media.url))
            )
        };
        let caption = non_empty(media.caption.as_deref());
        self.text.push(caption.map_or_else(
            || media.url.clone(),
            |caption| format!("{caption}\n{}", media.url),
        ));
        self.html.push(paragraph(caption, &shown));
        self.html_needed = true;
    }

    fn attached(&mut self, media: &MediaContent, mime_type: String, data: Vec<u8>) {
        let name = non_empty(media.filename.as_deref()).map_or_else(
            || {
                let subtype = mime_type.split_once('/').map_or("", |(_, subtype)| subtype);
                let subtype = if subtype.is_empty() { "bin" } else { subtype };
                format!("attachment.{subtype}")
            },
            str::to_owned,
        );
        let caption = non_empty(media.caption.as_deref());
        let said = caption.unwrap_or(&name).to_owned();
        self.text.push(said.clone());
        if !(self.inline_pictures && is_picture(&mime_type)) {
            self.html.push(format!("<p>{}</p>", escaped(&said)));
            self.files.push(EmailFile {
                filename: name,
                mime_type,
                data,
                content_id: None,
            });
            return;
        }
        let shown_before = self.files.iter().filter(|file| file.content_id.is_some());
        let content_id = format!("image-{}", shown_before.count() + 1);
        let alt = escape(non_empty(media.filename.as_deref()).unwrap_or_default());
        let shown = format!(r#"<img src="cid:{content_id}" alt="{alt}">"#);
        self.html.push(paragraph(caption, &shown));
        self.html_needed = true;
        self.files.push(EmailFile {
            filename: name,
            mime_type,
            data,
            content_id: Some(content_id),
        });
    }
}

/// `text`, `None` when it is empty: Python reads an empty text as none.
fn non_empty(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

/// Whether `url` is a link a reader fetches, its scheme `http` or `https`
/// in any case: Python's `is_link`.
fn is_link(url: &str) -> bool {
    ["http://", "https://"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
    })
}

/// Whether `mime_type` is a picture's: its type `image`, past the
/// whitespace Python's `str.strip` drops, in any case.
fn is_picture(mime_type: &str) -> bool {
    let kind = mime_type.split('/').next().unwrap_or_default();
    python_strip(kind).eq_ignore_ascii_case("image")
}

/// Whether the payload of the `data:` URI `url` is base64: the last
/// parameter of its header is `base64`, past whitespace, in any case, as
/// Python's `is_base64_data_uri` reads it.
fn is_base64(url: &str) -> bool {
    let header = url.split(',').next().unwrap_or_default();
    header
        .rsplit_once(';')
        .is_some_and(|(_, last)| python_strip(last).eq_ignore_ascii_case("base64"))
}

/// `text` without the whitespace Python's `str.strip` drops around it.
fn python_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// The HTML paragraph of a media `shown`, after its caption.
fn paragraph(caption: Option<&str>, shown: &str) -> String {
    caption.map_or_else(
        || format!("<p>{shown}</p>"),
        |caption| format!("<p>{}<br>{shown}</p>", escaped(caption)),
    )
}

/// `text` as HTML: its markup characters escaped, its line breaks kept.
fn escaped(text: &str) -> String {
    escape(text).replace('\n', "<br>")
}

/// `text` as Python's `html.escape` writes it, quotes included.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#x27;"),
            other => escaped.push(other),
        }
    }
    escaped
}
