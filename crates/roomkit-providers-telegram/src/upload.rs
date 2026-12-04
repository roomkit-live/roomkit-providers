//! A media's file, as Python's Telegram provider uploads it (`_upload_of`):
//! Telegram fetches a media by its http(s) link, and is uploaded a `data:`
//! URI's bytes, read as Python's `parse_data_uri` reads them, under the
//! media's name or `attachment.<subtype>`, typed as the URI says, else as
//! the media's type. Anything else, a reference among them, is refused.

use roomkit_core::rules::transcript::parse_data_uri;

/// The type a `data:` URI declaring none is read as, with no fallback:
/// Python's `parse_data_uri`'s.
const DEFAULT_TYPE: &str = "image/png";

/// The file a media is uploaded as.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Upload {
    /// Its name: the media's, else `attachment.<subtype>`.
    pub(crate) filename: String,
    /// Its media type: the URI's, else the media's.
    pub(crate) content_type: String,
    /// Its bytes.
    pub(crate) data: Vec<u8>,
}

/// A media Telegram cannot be sent: a reference (RFC §6.4), which it
/// cannot fetch; a `data:` URI that does not decode; or one whose media
/// type holds a control character, which no form part's header holds.
/// Python's `ValueError`, which a send refuses with `invalid_media`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unsendable;

/// The file the media at `url`, of the type `mime_type` and the name
/// `filename`, is uploaded as: `None` for a link Telegram fetches.
/// Python's `_upload_of`.
pub(crate) fn upload_of(
    url: &str,
    mime_type: &str,
    filename: Option<&str>,
) -> Result<Option<Upload>, Unsendable> {
    if is_link(url) {
        return Ok(None);
    }
    let (content_type, data) = data_uri(url, mime_type).ok_or(Unsendable)?;
    if content_type.chars().any(header_control) {
        return Err(Unsendable);
    }
    let named = filename.filter(|name| !name.is_empty());
    let filename = named.map_or_else(|| default_name(&content_type), str::to_owned);
    Ok(Some(Upload {
        filename,
        content_type,
        data,
    }))
}

/// Whether `url` is a link a reader fetches: Python's `is_link`, its first
/// eight characters, in lower case, starting with `http://` or `https://`.
fn is_link(url: &str) -> bool {
    let head: String = url.chars().take("https://".len()).collect();
    let head = head.to_lowercase();
    head.starts_with("http://") || head.starts_with("https://")
}

/// The media type and the bytes of the `data:` URI `url`, its type the
/// header's, else `fallback`, else `image/png`: a payload in base64 where
/// the header's last parameter says so, in any case, white space around it
/// aside; else percent-encoded octets. `None` where Python's
/// `parse_data_uri` raises: no `data:` URI, no payload, a base64 payload
/// that does not decode.
fn data_uri(url: &str, fallback: &str) -> Option<(String, Vec<u8>)> {
    let rest = url.strip_prefix("data:")?;
    let (header, payload) = rest.split_once(',').unwrap_or((rest, ""));
    if is_base64(header) {
        // The core reads a base64 payload as Python's `_base64_payload`.
        return parse_data_uri(url, Some(fallback)).ok();
    }
    if payload.is_empty() {
        return None;
    }
    let declared = header.split(';').next().unwrap_or_default();
    let kind = [declared, fallback]
        .into_iter()
        .find(|kind| !kind.is_empty())
        .unwrap_or(DEFAULT_TYPE);
    Some((kind.to_owned(), percent_decoded(payload)))
}

/// Whether a `data:` URI's header, past `data:`, says its payload is
/// base64: Python's `is_base64_data_uri`.
fn is_base64(header: &str) -> bool {
    let last = header.split(';').skip(1).last();
    last.is_some_and(|parameter| {
        parameter
            .trim_matches(python_space)
            .eq_ignore_ascii_case("base64")
    })
}

/// Whether `c` is white space as Python's `str.strip()` reads it: Unicode's,
/// and the separators U+001C to U+001F, which Rust's `char::is_whitespace`
/// does not count.
fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// The octets a percent-encoded `payload` writes: its UTF-8 bytes, each `%`
/// and two hex digits read as the byte they name, any other `%` kept as
/// written, as Python's `urllib.parse.unquote_to_bytes` reads them.
fn percent_decoded(payload: &str) -> Vec<u8> {
    let bytes = payload.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let escape = bytes.get(at + 1..at + 3).filter(|_| byte == b'%');
        if let Some(named) = escape.and_then(hex_byte) {
            decoded.push(named);
            at += 3;
        } else {
            decoded.push(byte);
            at += 1;
        }
    }
    decoded
}

/// The byte two ASCII hex digits name, `None` for anything else.
fn hex_byte(digits: &[u8]) -> Option<u8> {
    let [high, low] = digits else {
        return None;
    };
    let value = |digit: u8| {
        char::from(digit)
            .to_digit(16)
            .and_then(|v| u8::try_from(v).ok())
    };
    Some(value(*high)? << 4 | value(*low)?)
}

/// Whether `c` is a control character a form part's header cannot hold,
/// as Python's client refuses it: any but a tab.
fn header_control(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{a}'..='\u{1f}' | '\u{7f}')
}

/// The name of a file of the media type `content_type`, which names none:
/// `attachment.<subtype>`, `attachment.bin` for a type of no subtype.
fn default_name(content_type: &str) -> String {
    let subtype = content_type
        .split_once('/')
        .map_or("", |(_, subtype)| subtype);
    let subtype = if subtype.is_empty() { "bin" } else { subtype };
    format!("attachment.{subtype}")
}

#[cfg(test)]
mod tests {
    use super::{Unsendable, data_uri, upload_of};

    /// A URI, and the media type and bytes Python reads of it, if any.
    type Read<'a> = (&'a str, Option<(&'a str, &'a [u8])>);

    /// What Python's `parse_data_uri(url, fallback_mime=...)` reads, each
    /// case as Python 3.13 gave it.
    #[test]
    fn a_data_uri_is_read_as_python_reads_it() {
        let read = |url: &str| data_uri(url, "application/octet-stream");
        let cases: [Read<'_>; 8] = [
            (
                "data:text/plain,a%zz%4%+f%41%%42%",
                Some(("text/plain", b"a%zz%4%+fA%B%")),
            ),
            (
                "data:,Caf%C3%A9",
                Some(("application/octet-stream", b"Caf\xc3\xa9")),
            ),
            (
                "data:text/plain;charset=utf-8,%E2%82%AC",
                Some(("text/plain", b"\xe2\x82\xac")),
            ),
            ("data:text/plain;base64 ,aGk", Some(("text/plain", b"hi"))),
            ("data:text/plain;base64;x,aGk", Some(("text/plain", b"aGk"))),
            ("data:x;\u{1c}BASE64\u{1f},aGk=", Some(("x", b"hi"))),
            ("data:text/plain,", None),
            ("data:image/png;base64,@@", None),
        ];
        for (url, expected) in cases {
            let expected = expected.map(|(kind, data)| (kind.to_owned(), data.to_vec()));
            assert_eq!(read(url), expected, "{url}");
        }
    }

    /// A link is fetched; a reference, and a scheme Python's
    /// `parse_data_uri` does not read, are refused.
    #[test]
    fn only_a_link_or_a_data_uri_is_sent() {
        assert_eq!(
            upload_of("HTTPS://cdn.example.com/a.png", "image/png", None),
            Ok(None)
        );
        assert_eq!(
            upload_of("app-media://photo-42", "image/png", None),
            Err(Unsendable)
        );
        assert_eq!(
            upload_of("DATA:image/png;base64,aGk=", "image/png", None),
            Err(Unsendable)
        );
        let upload = upload_of("data:image/;base64,aGk=", "image/png", Some(""));
        assert_eq!(upload.unwrap().unwrap().filename, "attachment.bin");
    }
}
