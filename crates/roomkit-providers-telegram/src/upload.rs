//! A media's file, as Python's Telegram provider uploads it (`_upload_of`):
//! Telegram fetches a media by its http(s) link, and is uploaded a `data:`
//! URI's bytes, read as Python's `parse_data_uri` reads them, under the
//! media's name or `attachment.<subtype>`, typed as the URI says, else as
//! the media's type. Anything else, a reference among them, is refused.

use roomkit_core::rules::transcript::parse_data_uri;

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

/// The media type and the bytes of the `data:` URI `url`, as the core's
/// `parse_data_uri` reads them, Python's: its type the header's, else
/// `fallback`, else `image/png`; a payload in base64 where the header's
/// last parameter says so, else percent-encoded octets. `None` where
/// Python's raises: no `data:` URI, no payload, a base64 payload that does
/// not decode.
fn data_uri(url: &str, fallback: &str) -> Option<(String, Vec<u8>)> {
    parse_data_uri(url, Some(fallback)).ok()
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
