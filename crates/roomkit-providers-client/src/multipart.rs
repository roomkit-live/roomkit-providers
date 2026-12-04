//! A `multipart/form-data` body (RFC 7578), as an endpoint that takes files
//! is sent one: the images API's edits take their references and their mask
//! so. A provider builds its parts and sends the body this module writes,
//! with the `Content-Type` it names; a replay reads a body back into its
//! parts.

use std::collections::hash_map::RandomState;
use std::fmt::Write as _;
use std::hash::BuildHasher as _;
use std::sync::atomic::{AtomicU64, Ordering};

/// One part of a body: a field, or a file with its name and its media type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// The name the part is sent under.
    pub name: String,
    /// The file's name, for a part that is a file.
    pub filename: Option<String>,
    /// The file's media type, for a part that is a file.
    pub content_type: Option<String>,
    /// The part's value: a field's text, a file's bytes.
    pub data: Vec<u8>,
}

impl Part {
    /// The field `name` holding `text`.
    pub fn field(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            filename: None,
            content_type: None,
            data: text.into().into_bytes(),
        }
    }

    /// The file `filename` of the media type `content_type`, holding
    /// `data`, under `name`.
    pub fn file(
        name: impl Into<String>,
        filename: impl Into<String>,
        content_type: impl Into<String>,
        data: Vec<u8>,
    ) -> Self {
        Self {
            name: name.into(),
            filename: Some(filename.into()),
            content_type: Some(content_type.into()),
            data,
        }
    }
}

/// Why a body cannot be written: a part's media type holds a character
/// that would end its header and start another, which Python's client
/// refuses in a header's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unwritable;

impl std::fmt::Display for Unwritable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a part of the body holds a control character in its header")
    }
}

impl std::error::Error for Unwritable {}

/// The `Content-Type` of a multipart body, and the body of `parts`, in
/// order, under a boundary drawn at random, as Python's client draws one.
///
/// # Errors
///
/// [`Unwritable`] for a part whose name, file name or media type holds a
/// control character.
pub fn encoded(parts: &[Part]) -> Result<(String, Vec<u8>), Unwritable> {
    let boundary = boundary();
    let mut body = Vec::new();
    for part in parts {
        if part
            .content_type
            .as_deref()
            .is_some_and(|value| value.chars().any(forbidden))
        {
            return Err(Unwritable);
        }
        let mut head = format!("--{boundary}\r\n");
        let _ = write!(
            head,
            "Content-Disposition: form-data; name=\"{}\"",
            quoted(&part.name)
        );
        if let Some(filename) = &part.filename {
            let _ = write!(head, "; filename=\"{}\"", quoted(filename));
        }
        head.push_str("\r\n");
        if let Some(content_type) = &part.content_type {
            let _ = write!(head, "Content-Type: {content_type}\r\n");
        }
        head.push_str("\r\n");
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(&part.data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok((format!("multipart/form-data; boundary={boundary}"), body))
}

/// A name or a file name within its quotes, as Python's client writes it
/// (HTML's form encoding): a quote as `%22`, a backslash doubled, and a
/// control character but the escape as `%XX`.
fn quoted(name: &str) -> String {
    let mut quoted = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '"' => quoted.push_str("%22"),
            '\\' => quoted.push_str("\\\\"),
            '\u{0}'..='\u{1a}' | '\u{1c}'..='\u{1f}' => {
                let _ = write!(quoted, "%{:02X}", u32::from(c));
            }
            other => quoted.push(other),
        }
    }
    quoted
}

/// Whether `c` is refused in a header's value, as Python's client refuses
/// it: a control character but a tab.
fn forbidden(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{a}'..='\u{1f}' | '\u{7f}')
}

/// A boundary of 128 bits drawn at random, as Python's client draws one
/// (`os.urandom(16)`): the hashes of a counter under keys the process
/// draws from the system, which no part's bytes can foresee.
fn boundary() -> String {
    static DRAWN: AtomicU64 = AtomicU64::new(0);
    let drawn = DRAWN.fetch_add(1, Ordering::Relaxed);
    let keys = RandomState::new();
    let [high, low] = [0_u64, 1].map(|half| keys.hash_one((drawn, half)));
    format!("{high:016x}{low:016x}")
}

/// The parts of `body`, a body whose `Content-Type` is `content_type`, in
/// order; `None` for a body that is not one: what a replay reads of a body
/// sent.
#[cfg(any(test, feature = "harness"))]
#[must_use]
pub fn parsed(body: &[u8], content_type: &str) -> Option<Vec<Part>> {
    let boundary = content_type
        .split(';')
        .map(str::trim)
        .find_map(|parameter| parameter.strip_prefix("boundary="))?
        .trim_matches('"');
    let delimiter = format!("--{boundary}");
    let between = format!("\r\n{delimiter}");
    let mut parts = Vec::new();
    let mut rest = body.strip_prefix(delimiter.as_bytes())?;
    loop {
        if rest.starts_with(b"--") {
            return Some(parts);
        }
        rest = rest.strip_prefix(b"\r\n")?;
        let end = find(rest, between.as_bytes())?;
        parts.push(part_of(rest.get(..end)?)?);
        rest = rest.get(end + between.len()..)?;
    }
}

/// One part, its headers then its value.
#[cfg(any(test, feature = "harness"))]
fn part_of(raw: &[u8]) -> Option<Part> {
    let split = find(raw, b"\r\n\r\n")?;
    let headers = std::str::from_utf8(raw.get(..split)?).ok()?;
    let data = raw.get(split + 4..)?.to_vec();
    let (mut name, mut filename, mut content_type) = (None, None, None);
    for line in headers.split("\r\n") {
        let (header, value) = line.split_once(':')?;
        match header.trim().to_ascii_lowercase().as_str() {
            "content-disposition" => {
                name = parameter(value, "name").map(unquoted);
                filename = parameter(value, "filename").map(as_written);
            }
            "content-type" => content_type = Some(value.trim().to_owned()),
            _ => {}
        }
    }
    Some(Part {
        name: name?,
        filename,
        content_type,
        data,
    })
}

/// The parameter `wanted` of a `Content-Disposition`, as the capture finds
/// a part's (Python's `email`, `get_param`): the first named so in any
/// case, its value as written, stripped. The capture unquotes a name;
/// a file's name it writes between its quotes ([`as_written`]). What a
/// client writes reads alike; RFC 2231's `filename*`, which none writes,
/// is not read.
#[cfg(any(test, feature = "harness"))]
fn parameter<'a>(value: &'a str, wanted: &str) -> Option<&'a str> {
    parameters(value).find_map(|parameter| {
        let (key, quoted) = parameter.split_once('=').unwrap_or((parameter, ""));
        (python_strip(key).to_lowercase() == wanted).then(|| python_strip(quoted))
    })
}

/// A file's name as the capture writes it: between its quotes, as Python's
/// `email` writes back the value it read (`get_param` unquoting nothing):
/// a quoted string's escapes read (a backslash takes the character after
/// it), then `\` and `"` escaped again (`email.utils.quote`); a value
/// without quotes unquoted as [`unquoted`] does first. A backslash a client
/// leaves unescaped is lost, where Python's client doubles it.
#[cfg(any(test, feature = "harness"))]
fn as_written(value: &str) -> String {
    let read = match value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    {
        Some(quoted) => {
            let mut read = String::with_capacity(quoted.len());
            let mut chars = quoted.chars();
            while let Some(c) = chars.next() {
                let escaped = if c == '\\' { chars.next() } else { None };
                read.push(escaped.unwrap_or(c));
            }
            read
        }
        None => unquoted(value),
    };
    read.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The parameters of a header's value, split as Python's `email` splits
/// them (`_parseparam`): at a `;` past an even count of quotes, a quote a
/// backslash leads not counted.
#[cfg(any(test, feature = "harness"))]
fn parameters(value: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(value);
    std::iter::from_fn(move || {
        let text = rest?;
        let (parameter, after) = text
            .match_indices(';')
            .find_map(|(at, _)| {
                let (before, after) = text.split_at_checked(at)?;
                quotes_closed(before).then_some((before, after))
            })
            .unwrap_or((text, ""));
        rest = after.strip_prefix(';');
        Some(parameter)
    })
}

/// Whether `text` closes each quoted string it opens, as Python's `email`
/// counts: its quotes but those a backslash leads.
#[cfg(any(test, feature = "harness"))]
fn quotes_closed(text: &str) -> bool {
    (text.matches('"').count() - text.matches("\\\"").count()).is_multiple_of(2)
}

/// `value` unquoted as Python's `email.utils.unquote` unquotes it: within
/// its quotes, `\\` read as `\` then `\"` as `"`; within `<` and `>`, as it
/// is.
#[cfg(any(test, feature = "harness"))]
fn unquoted(value: &str) -> String {
    let within = |open, close| value.strip_prefix(open)?.strip_suffix(close);
    if let Some(quoted) = within('"', '"') {
        return quoted.replace("\\\\", "\\").replace("\\\"", "\"");
    }
    within('<', '>').unwrap_or(value).to_owned()
}

/// `text` as Python's `str.strip()` takes it: without the white space at its
/// ends, U+001C to U+001F included.
#[cfg(any(test, feature = "harness"))]
fn python_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// Where `needle` first starts in `haystack`.
#[cfg(any(test, feature = "harness"))]
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_reads_back_as_its_parts() {
        let parts = vec![
            Part::field("prompt", "paint the sky"),
            Part::field("n", "1"),
            Part::file(
                "image[]",
                "reference-0.png",
                "image/png",
                b"\x89PNG\r\n--".to_vec(),
            ),
        ];
        let (content_type, body) = encoded(&parts).unwrap();
        assert!(content_type.starts_with("multipart/form-data; boundary="));
        assert_eq!(parsed(&body, &content_type), Some(parts));
    }

    #[test]
    fn each_body_draws_its_own_boundary() {
        let parts = [Part::field("n", "1")];
        let (first, _) = encoded(&parts).unwrap();
        let (second, _) = encoded(&parts).unwrap();
        assert_ne!(first, second);
    }

    // A media type that would end its header and start another is refused,
    // as Python's client refuses one; a tab is kept.
    #[test]
    fn a_control_character_in_a_media_type_is_refused() {
        let injected =
            "image/png\r\n\r\nx\r\n--boundary\r\nContent-Disposition: form-data; name=\"n\"";
        let part =
            |media_type: &str| Part::file("image[]", "reference-0.png", media_type, b"x".to_vec());
        assert_eq!(encoded(&[part(injected)]), Err(Unwritable));
        assert_eq!(encoded(&[part("image/png\u{7f}")]), Err(Unwritable));
        assert!(encoded(&[part("image/png;\tq=1")]).is_ok());
    }

    // A name and a file name are written as Python's client writes them: a
    // quote, a backslash and a control character encoded, never a line
    // break that would start a header.
    #[test]
    fn a_name_is_encoded_as_python_s_client_encodes_it() {
        assert_eq!(quoted("a\"b\\c\r\nd\u{1b}"), "a%22b\\\\c%0D%0Ad\u{1b}");
        let part = Part::file("image[]", "a\r\nb.png", "image/png", b"x".to_vec());
        let (content_type, body) = encoded(std::slice::from_ref(&part)).unwrap();
        let read = parsed(&body, &content_type).unwrap();
        assert_eq!(read[0].filename.as_deref(), Some("a%0D%0Ab.png"));
    }

    // A `;` or a backslash, which Python's client writes within the
    // quotes, reads back as the capture reads it (Python's `email`): a
    // name whole, a file's name as written, its backslash doubled.
    #[test]
    fn a_name_that_holds_a_semicolon_or_a_backslash_reads_back_whole() {
        let part = Part::file("a;b\\c", "x;y\\z.png", "image/png", b"x".to_vec());
        let (content_type, body) = encoded(std::slice::from_ref(&part)).unwrap();
        let written = Part {
            filename: Some("x;y\\\\z.png".to_owned()),
            ..part
        };
        assert_eq!(parsed(&body, &content_type), Some(vec![written]));
    }

    // What the capture reads of each disposition with Python's `email`
    // (`get_param("name")`, and `get_param("filename", unquote=False)`
    // between its quotes), probed on Python 3.13 with the capture's policy.
    #[test]
    fn a_disposition_reads_as_python_s_email_reads_it() {
        for (disposition, name, filename) in [
            (
                r#"form-data; name="a;b"; filename="a;b\\c.png""#,
                Some("a;b"),
                Some("a;b\\\\c.png"),
            ),
            (
                r#"form-data; name=" x "; filename=" lead .png ""#,
                Some(" x "),
                Some(" lead .png "),
            ),
            (
                r#"form-data; name="a\\b"; filename="<a.png>""#,
                Some("a\\b"),
                Some("<a.png>"),
            ),
            (
                r#"form-data; name="a\\"; filename="f.png""#,
                Some("a\"; filename=\"f.png"),
                None,
            ),
            (
                r#"form-data; NAME="x"; Filename = "y""#,
                Some("x"),
                Some("y"),
            ),
            (
                r#"form-data; name; filename="f.png""#,
                Some(""),
                Some("f.png"),
            ),
            (
                r#"form-data; name="x\"y"; filename="\"q\"""#,
                Some("x\"y"),
                Some("\\\"q\\\""),
            ),
            (
                r#"form-data; name="n"; filename="a\b.png""#,
                Some("n"),
                Some("ab.png"),
            ),
            (
                r#"form-data; name="n"; filename=f.png"#,
                Some("n"),
                Some("f.png"),
            ),
            ("form-data", None, None),
        ] {
            let headers = format!("Content-Disposition: {disposition}\r\n\r\nx");
            let read = part_of(headers.as_bytes());
            assert_eq!(
                read.as_ref().map(|part| part.name.as_str()),
                name,
                "{disposition}"
            );
            assert_eq!(
                read.as_ref().and_then(|part| part.filename.as_deref()),
                filename,
                "{disposition}"
            );
        }
    }

    #[test]
    fn a_body_that_is_no_multipart_is_none() {
        assert_eq!(parsed(b"{}", "application/json"), None);
        assert_eq!(parsed(b"garbage", "multipart/form-data; boundary=x"), None);
    }
}
