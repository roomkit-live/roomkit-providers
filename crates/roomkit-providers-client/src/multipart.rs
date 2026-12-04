//! A `multipart/form-data` body (RFC 7578), as an endpoint that takes files
//! is sent one: the images API's edits take their references and their mask
//! so. A provider builds its parts and sends the body this module writes,
//! with the `Content-Type` it names; a replay reads a body back into its
//! parts as they are written.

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
    /// The part's media type: a file's, or a field's where its client
    /// writes one.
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

/// How a part's name and file name are written within their quotes, as
/// the Python client a provider mirrors writes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quoting {
    /// httpx2's (HTML's form encoding): a quote as `%22`, a backslash
    /// doubled, and a control character but the escape as `%XX`.
    Httpx,
    /// aiohttp's form with `quote_fields=False`, as discord.py builds it:
    /// a quote and a backslash escaped with a backslash, a tab as is, and
    /// any other control character refused, as aiohttp refuses one in a
    /// header.
    Aiohttp,
}

/// Why a body cannot be written: a part's media type holds a character
/// that would end its header and start another, which Python's client
/// refuses in a header's value; or, under [`Quoting::Aiohttp`], its name
/// or file name holds a control character but a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unwritable;

impl std::fmt::Display for Unwritable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a part of the body holds a control character in its header")
    }
}

impl std::error::Error for Unwritable {}

/// The `Content-Type` of a multipart body, and the body of `parts`, in
/// order, under a boundary drawn at random, as Python's client draws one:
/// [`encoded_with`] httpx2's quoting.
///
/// # Errors
///
/// [`Unwritable`] for a part whose media type holds a control character
/// but a tab.
pub fn encoded(parts: &[Part]) -> Result<(String, Vec<u8>), Unwritable> {
    encoded_with(parts, Quoting::Httpx)
}

/// The `Content-Type` of a multipart body, and the body of `parts`, in
/// order, their names and file names written as `quoting` says, under a
/// boundary drawn at random, as Python's client draws one.
///
/// # Errors
///
/// [`Unwritable`] for a part whose media type holds a control character
/// but a tab, or whose name or file name holds one under
/// [`Quoting::Aiohttp`].
pub fn encoded_with(parts: &[Part], quoting: Quoting) -> Result<(String, Vec<u8>), Unwritable> {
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
            quoting.quoted(&part.name)?
        );
        if let Some(filename) = &part.filename {
            let _ = write!(head, "; filename=\"{}\"", quoting.quoted(filename)?);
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

impl Quoting {
    /// `name` as written within its quotes.
    fn quoted(self, name: &str) -> Result<String, Unwritable> {
        match self {
            Self::Httpx => Ok(quoted(name)),
            Self::Aiohttp if name.chars().any(forbidden) => Err(Unwritable),
            Self::Aiohttp => Ok(name.replace('\\', "\\\\").replace('"', "\\\"")),
        }
    }
}

/// A name or a file name within its quotes, as httpx2 writes it (HTML's
/// form encoding): a quote as `%22`, a backslash doubled, and a control
/// character but the escape as `%XX`.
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

/// A part of a body as its client wrote it: what a replay compares to the
/// capture's reading of the body Python sent (`multipart_form` in
/// `scripts/wire_capture.py`), which reads it alike. Nothing is unquoted,
/// unescaped, stripped, folded in case or defaulted, so that a name padded,
/// quoted or escaped otherwise than Python's client writes it is a
/// difference.
#[cfg(any(test, feature = "harness"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    /// The `name` parameter of the part's `Content-Disposition`, as written
    /// (`written_parameter`): `"prompt"`, its quotes kept.
    pub name: Option<String>,
    /// Its `filename` parameter, as written: the part is a file where it
    /// names one.
    pub filename: Option<String>,
    /// Its `Content-Type` header, as written.
    pub content_type: Option<String>,
    /// The part's value: a field's text, a file's bytes.
    pub data: Vec<u8>,
}

/// The parts of `body`, a body whose `Content-Type` is `content_type`, in
/// order, as written; `None` for a body that is not one: what a replay
/// reads of a body sent.
///
/// A part header folded over two lines, the second starting with white
/// space, is out of scope: neither Python's client nor [`encoded`] writes
/// one, and the readers read it apart. This one refuses the body, or reads
/// a second line holding a `:` as a header of its own, as the binding's
/// reader reads any second line; the capture keeps the fold in the
/// header's value.
#[cfg(any(test, feature = "harness"))]
#[must_use]
pub fn parsed(body: &[u8], content_type: &str) -> Option<Vec<Written>> {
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

/// One part, its headers then its value. A header is read on its line: its
/// name in any case, the first of a name kept, its value without the white
/// space (space, tab) at its ends, which HTTP does not count in a value.
#[cfg(any(test, feature = "harness"))]
fn part_of(raw: &[u8]) -> Option<Written> {
    let split = find(raw, b"\r\n\r\n")?;
    let headers = std::str::from_utf8(raw.get(..split)?).ok()?;
    let data = raw.get(split + 4..)?.to_vec();
    let (mut disposition, mut content_type) = (None, None);
    for line in headers.split("\r\n") {
        let (header, value) = line.split_once(':')?;
        let value = value.trim_matches(WHITE_SPACE);
        match header
            .trim_matches(WHITE_SPACE)
            .to_ascii_lowercase()
            .as_str()
        {
            "content-disposition" => disposition = disposition.or(Some(value)),
            "content-type" => content_type = content_type.or(Some(value)),
            _ => {}
        }
    }
    let disposition = disposition.unwrap_or_default();
    Some(Written {
        name: written_parameter(disposition, "name"),
        filename: written_parameter(disposition, "filename"),
        content_type: content_type.map(str::to_owned),
        data,
    })
}

/// The white space at the ends of a header's value or of a parameter, which
/// is not read as part of it.
#[cfg(any(test, feature = "harness"))]
const WHITE_SPACE: [char; 2] = [' ', '\t'];

/// The parameter `wanted` of a header's `value`, as written: past the
/// value's first item, the first parameter named `wanted`, in that case,
/// its value from past its `=` to the `;` that ends it, its quotes and
/// backslashes kept, without the white space at its ends; `""` for a
/// parameter written without a `=`; `None` where none is named so.
#[cfg(any(test, feature = "harness"))]
fn written_parameter(value: &str, wanted: &str) -> Option<String> {
    parameters(value).skip(1).find_map(|parameter| {
        let (name, written) = parameter.split_once('=').unwrap_or((parameter, ""));
        (name.trim_matches(WHITE_SPACE) == wanted)
            .then(|| written.trim_matches(WHITE_SPACE).to_owned())
    })
}

/// `value` split at each `;` outside a quoted string, in which a backslash
/// escapes the character after it: its first item, then each parameter as
/// written.
#[cfg(any(test, feature = "harness"))]
fn parameters(value: &str) -> impl Iterator<Item = &str> {
    let (mut quoted, mut escaped) = (false, false);
    value.split(move |c: char| {
        if escaped {
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else {
            return c == ';' && !quoted;
        }
        false
    })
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

    /// A part as written, with its name and file name in quotes.
    fn written(
        name: &str,
        filename: Option<&str>,
        content_type: Option<&str>,
        data: &[u8],
    ) -> Written {
        Written {
            name: Some(format!("\"{name}\"")),
            filename: filename.map(|filename| format!("\"{filename}\"")),
            content_type: content_type.map(str::to_owned),
            data: data.to_vec(),
        }
    }

    #[test]
    fn a_body_reads_back_as_written() {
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
        assert_eq!(
            parsed(&body, &content_type),
            Some(vec![
                written("prompt", None, None, b"paint the sky"),
                written("n", None, None, b"1"),
                written(
                    "image[]",
                    Some("reference-0.png"),
                    Some("image/png"),
                    b"\x89PNG\r\n--"
                ),
            ])
        );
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

    // A name and a file name are written as httpx2 writes them: a
    // quote, a backslash and a control character encoded, never a line
    // break that would start a header.
    #[test]
    fn a_name_is_encoded_as_python_s_client_encodes_it() {
        assert_eq!(quoted("a\"b\\c\r\nd\u{1b}"), "a%22b\\\\c%0D%0Ad\u{1b}");
        let part = Part::file("image[]", "a\r\nb.png", "image/png", b"x".to_vec());
        let (content_type, body) = encoded(std::slice::from_ref(&part)).unwrap();
        let read = parsed(&body, &content_type).unwrap();
        assert_eq!(read[0].filename.as_deref(), Some("\"a%0D%0Ab.png\""));
    }

    // Under aiohttp's quoting (discord.py's form), a quote and a backslash
    // are escaped with a backslash and a tab kept, in a name as in a file
    // name; any other control character is refused, as aiohttp refuses it.
    #[test]
    fn a_name_is_written_as_aiohttp_writes_it() {
        let quoting = Quoting::Aiohttp;
        assert_eq!(
            quoting.quoted("a\"b\\c\td;é%22"),
            Ok("a\\\"b\\\\c\td;é%22".to_owned())
        );
        for refused in ["\u{0}", "\u{8}", "\n", "\r", "\u{1b}", "\u{1f}", "\u{7f}"] {
            assert_eq!(
                quoting.quoted(&format!("a{refused}b")),
                Err(Unwritable),
                "{refused:?}"
            );
        }
        let part = Part::file("files[0]", "a\"b.png", "image/png", b"x".to_vec());
        let (content_type, body) = encoded_with(std::slice::from_ref(&part), quoting).unwrap();
        let read = parsed(&body, &content_type).unwrap();
        assert_eq!(read[0].name.as_deref(), Some(r#""files[0]""#));
        assert_eq!(read[0].filename.as_deref(), Some(r#""a\"b.png""#));
        let named = Part::field("a\u{7f}", "x");
        assert_eq!(encoded_with(&[named], quoting), Err(Unwritable));
    }

    // A `;` or a backslash, which Python's client writes as is within the
    // quotes, the backslash doubled, ends no parameter.
    #[test]
    fn a_name_that_holds_a_semicolon_or_a_backslash_reads_back_whole() {
        let part = Part::file("a;b\\c", "x;y\\z.png", "image/png", b"x".to_vec());
        let (content_type, body) = encoded(std::slice::from_ref(&part)).unwrap();
        let read = parsed(&body, &content_type).unwrap();
        assert_eq!(read[0].name.as_deref(), Some(r#""a;b\\c""#));
        assert_eq!(read[0].filename.as_deref(), Some(r#""x;y\\z.png""#));
    }

    // What the capture reads of each disposition (`written_parameter` in
    // scripts/wire_capture.py), and the binding's replay alike: each
    // parameter as written, only a space or a tab trimmed at its ends.
    #[test]
    fn a_disposition_s_parameters_read_as_written() {
        for (disposition, name, filename) in [
            (
                r#"form-data; name="a;b"; filename="a;b\\c.png""#,
                Some(r#""a;b""#),
                Some(r#""a;b\\c.png""#),
            ),
            (
                r#"form-data; name=" x "; filename=" lead .png ""#,
                Some(r#"" x ""#),
                Some(r#"" lead .png ""#),
            ),
            (
                r#"form-data; name="a\\"; filename="f.png""#,
                Some(r#""a\\""#),
                Some(r#""f.png""#),
            ),
            (r#"form-data; NAME="x"; Filename = "y""#, None, None),
            (
                r#"form-data; name; filename="f.png""#,
                Some(""),
                Some(r#""f.png""#),
            ),
            (
                r#"form-data; name="x\"y"; filename="\"q\"""#,
                Some(r#""x\"y""#),
                Some(r#""\"q\"""#),
            ),
            (
                "form-data;name =\t\"x\" ;filename=f.png",
                Some(r#""x""#),
                Some("f.png"),
            ),
            (
                r#"form-data; name="<a>"; filename="<a.png>""#,
                Some(r#""<a>""#),
                Some(r#""<a.png>""#),
            ),
            ("form-data", None, None),
            (
                "form-data; filename=\"f.png\"; name=\"x\"\u{b}",
                Some("\"x\"\u{b}"),
                Some(r#""f.png""#),
            ),
        ] {
            let headers = format!("Content-Disposition: {disposition}\r\n\r\nx");
            let read = part_of(headers.as_bytes()).unwrap();
            assert_eq!(read.name.as_deref(), name, "{disposition}");
            assert_eq!(read.filename.as_deref(), filename, "{disposition}");
        }
    }

    // A part's media type is read as written, the first one where two are,
    // and none where it has none: no case folded, no parameter dropped, no
    // type assumed, only a space or a tab trimmed at its ends.
    #[test]
    fn a_media_type_reads_as_written() {
        for (headers, content_type) in [
            (
                "Content-Type: \tImage/PNG; q=1 \r\nContent-Disposition: form-data; name=\"f\"",
                Some("Image/PNG; q=1"),
            ),
            (
                "content-type: a/b\r\nCONTENT-TYPE: c/d\r\nContent-Disposition: form-data",
                Some("a/b"),
            ),
            ("Content-Disposition: form-data; name=\"f\"", None),
            (
                "Content-Type: a/b\u{b}\r\nContent-Disposition: form-data; name=\"f\"",
                Some("a/b\u{b}"),
            ),
        ] {
            let read = part_of(format!("{headers}\r\n\r\nx").as_bytes()).unwrap();
            assert_eq!(read.content_type.as_deref(), content_type, "{headers}");
        }
    }

    #[test]
    fn a_body_that_is_no_multipart_is_none() {
        assert_eq!(parsed(b"{}", "application/json"), None);
        assert_eq!(parsed(b"garbage", "multipart/form-data; boundary=x"), None);
    }
}
