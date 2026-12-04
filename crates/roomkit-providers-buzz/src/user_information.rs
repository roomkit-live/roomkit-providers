//! A URL's user information left out of what a host may log or show: the
//! words of a failure, a configuration's debug form. websockets repeats a
//! proxy or a relay URL it refuses, and a redirect it will not follow, as
//! written, a password among the rest. The rules are RoomKit's, which the
//! Python provider follows word for word (`roomkit.providers.utils`).

use crate::relay::Split;

/// `url` as written, without its user information: unchanged where it
/// holds no `@`; else what follows its last `@`, after the scheme and its
/// `://` where what precedes the first `://` before that `@` is a scheme.
/// Read on the text as written, whatever form the URL has (no `//`, a `/`,
/// `?`, `#` or `://` in the password), so that no part of a password stays.
pub(crate) fn without_user_information(url: &str) -> String {
    let Some((before, after)) = url.rsplit_once('@') else {
        return url.to_owned();
    };
    match before.split_once("://") {
        Some((scheme, _)) if is_a_scheme(scheme) => format!("{scheme}://{after}"),
        _ => after.to_owned(),
    }
}

/// `url` without a password, for a refusal that repeats it whole: Python's
/// `without_unread_user_information`. With an `@`, its user information is
/// left out ([`without_user_information`]). With none, it is kept where it
/// can only be an address (`http://proxy:8080`, `http://proxy:8080/`,
/// `http://proxy/x`, `http://[::1]/x`, `proxy:3128`), and written `***`
/// where it can hold a password:
///
/// - after a scheme, `scheme://***`: a port that does not read
///   (`http://user:s3cret`), or a `:` where the host stands, outside an
///   IPv6 address's brackets, followed by more than a lone `/`. A password
///   with no host, cut on an unencoded `/`, `?` or `#`, reads as a port
///   then a path, a query or a fragment (`http://user:12/s3cret`,
///   `http://user:/s3cret`, `http://user:12?s3cret`, `http://:12/s3cret`,
///   `wss://user:12/s3cret#f`), which an address cannot be told from: a
///   proxy, a relay or a redirect written with a port then a path, a query
///   or a fragment (`http://127.0.0.1:8080/x`, which websockets refuses,
///   `ws://127.0.0.1:7777/relay#f`, `http://[::1]:8080/x`) is written
///   `scheme://***` too, the refusal's words kept;
/// - `***` for a URL with no scheme before its `://` (`user:s3cret://x`),
///   and for one with no `://` that holds a `/`, `?` or `#` or whose port
///   does not read (`user:s3cret`).
pub(crate) fn without_unread_user_information(url: &str) -> String {
    if url.contains('@') {
        return without_user_information(url);
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        let address = !url.contains(['/', '?', '#']) && port_reads(&format!("//{url}"));
        return if address { url } else { "***" }.to_owned();
    };
    if !is_a_scheme(scheme) {
        return "***".to_owned();
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let after_host = rest.get(host.len()..).unwrap_or_default();
    let cut = past_ipv6_address(host).contains(':') && !matches!(after_host, "" | "/");
    if cut || !port_reads(url) {
        format!("{scheme}://***")
    } else {
        url.to_owned()
    }
}

/// `host` past the IPv6 address it opens with in brackets, whose `:` are
/// no port's: what follows its first `]`; `host` whole otherwise.
fn past_ipv6_address(host: &str) -> &str {
    match host.split_once(']') {
        Some((_, after)) if host.starts_with('[') => after,
        _ => host,
    }
}

/// Whether `urlsplit` reads `url`'s port, or finds none.
fn port_reads(url: &str) -> bool {
    Split::of(url, "").and_then(|split| split.port()).is_ok()
}

/// `text` with the user information of each URL it writes left out, as
/// Python's `re.sub(r"([A-Za-z][A-Za-z0-9+.-]*://)[^\s/?#]*@", r"\1",
/// text)` leaves it out: a scheme, its `://`, then what comes up to the
/// last `@` before a space, `/`, `?` or `#` ends the authority.
pub(crate) fn without_urls_user_information(text: &str) -> String {
    let mut written = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("://") {
        written.push_str(before);
        written.push_str("://");
        rest = after;
        if !ends_in_a_scheme(before) {
            continue;
        }
        let end = after.find(|c: char| is_python_space(c) || "/?#".contains(c));
        let authority = end.and_then(|end| after.get(..end)).unwrap_or(after);
        if let Some(at) = authority.rfind('@') {
            rest = after.get(at + 1..).unwrap_or_default();
        }
    }
    written.push_str(rest);
    written
}

/// Whether `text` is a URI scheme (RFC 3986): a letter, then letters,
/// digits, `+`, `.` or `-`.
fn is_a_scheme(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && bytes.all(is_of_a_scheme)
}

/// Whether `text` ends in a scheme: its last signs that may be a scheme's
/// hold a letter, where one may begin.
fn ends_in_a_scheme(text: &str) -> bool {
    text.bytes()
        .rev()
        .take_while(|byte| is_of_a_scheme(*byte))
        .any(|byte| byte.is_ascii_alphabetic())
}

/// Whether `byte` may stand in a scheme after its first letter.
fn is_of_a_scheme(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"+.-".contains(&byte)
}

/// Whether Python's `\s` matches `c`: Unicode's spaces, and the four
/// separators below the space that Python counts among them.
fn is_python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

#[cfg(test)]
mod tests {
    use super::{without_urls_user_information, without_user_information};

    #[test]
    fn a_url_is_written_without_its_user_information() {
        for (url, shown) in [
            ("wss://relay.example/", "wss://relay.example/"),
            ("wss://user:s3cret@relay.example/", "wss://relay.example/"),
            ("ws://user:se/cret@h:1/#f", "ws://h:1/#f"),
            ("user:a://b@host", "host"),
            ("1http://u:p@h/x", "h/x"),
        ] {
            assert_eq!(without_user_information(url), shown, "{url}");
        }
    }

    // Python's pattern, read sign by sign: what it leaves in place too.
    #[test]
    fn each_url_of_a_text_is_written_without_its_user_information() {
        for (text, shown) in [
            (
                "cannot follow redirect to non-secure URI ws://user:s3cret@h/x",
                "cannot follow redirect to non-secure URI ws://h/x",
            ),
            ("a ws://u:p@h and wss://v@k/", "a ws://h and wss://k/"),
            ("1ws://u@h", "1ws://h"),
            ("://u@h", "://u@h"),
            ("ws://u:p/q@h", "ws://u:p/q@h"),
            ("ws://u:a@secret@h/x", "ws://h/x"),
            ("ws://u@h ws://v@k@l", "ws://h ws://l"),
            ("ws://u p@h", "ws://u p@h"),
            ("ws://u\u{1f}p@h", "ws://u\u{1f}p@h"),
            ("a://b://c@d", "a://b://d"),
            ("ws://h/no-user", "ws://h/no-user"),
        ] {
            assert_eq!(without_urls_user_information(text), shown, "{text}");
        }
    }
}
