//! What httpx, which buzzkit builds its client with at each post, makes of
//! the proxies the environment names: the words each post fails with where
//! it refuses one, as RoomKit's provider gives them
//! (`without_refused_url_pieces`), the piece of the URL they repeat written
//! `'***'` and a proxy whose scheme httpx refuses named without its user
//! information; else the proxies as httpx writes them again, which the HTTP
//! client is handed. Nothing of a password is written in the words: the
//! one piece of a URL left is what follows the last `@` of a proxy whose
//! scheme httpx refuses.
//!
//! httpx reads the proxies urllib reads of the environment
//! ([`proxy_variables`]): `http`'s, then `https`'s, then `all`'s, each with
//! `http://` written before it where it names no scheme; the first it
//! refuses fails the client. A star among the entries of `NO_PROXY` leaves
//! every proxy unread.

use roomkit_core::rules::python_repr;
use roomkit_providers_client::proxy_variables;

use super::httpx_url::{self, Refusal, Url};
use crate::json::python_strip;
use crate::user_information::without_user_information;

/// The schemes of a proxy httpx takes.
const PROXY_SCHEMES: [&str; 4] = ["http", "https", "socks5", "socks5h"];

/// The variables the HTTP client is built with in the environment of
/// `variables`, an environment's in its order: each proxy httpx takes as
/// httpx writes it again (a port in its number, a name in IDNA), with the
/// entries of `NO_PROXY`. They are `variables` themselves where httpx reads
/// no proxy, or where whether it takes one is not decided here (a port in
/// digits past ASCII). They may hold a password, and are never formatted.
///
/// # Errors
///
/// The words each post fails with, where httpx refuses a proxy.
pub(super) fn as_httpx_reads(
    variables: Vec<(String, String)>,
) -> Result<Vec<(String, String)>, String> {
    let named = proxy_variables(variables.iter().cloned());
    let exempted = named.get("no");
    let star = |entries: &String| entries.split(',').any(|entry| python_strip(entry) == "*");
    if exempted.is_some_and(star) {
        return Ok(variables);
    }
    let mut read = Vec::new();
    for scheme in ["http", "https", "all"] {
        let Some(written) = named.get(scheme) else {
            continue;
        };
        let url = if written.contains("://") {
            written.clone()
        } else {
            format!("http://{written}")
        };
        match taken(&url) {
            Ok(url) => read.push((format!("{scheme}_proxy"), url.dialed())),
            Err(Some(words)) => return Err(words),
            Err(None) => return Ok(variables),
        }
    }
    read.extend(exempted.map(|entries| ("no_proxy".to_owned(), entries.clone())));
    Ok(read)
}

/// `url` as httpx reads it as a proxy's.
///
/// # Errors
///
/// The words of its refusal, or `None` where it is not decided here.
fn taken(url: &str) -> Result<Url, Option<String>> {
    let read = httpx_url::read(url).map_err(words)?;
    if PROXY_SCHEMES.contains(&read.scheme.as_str()) {
        return Ok(read);
    }
    let named = masked(&read.shown());
    Err(Some(format!("Unknown scheme for proxy URL URL({named})")))
}

/// httpx's words of `refusal`, the piece of the URL they name written
/// `'***'`.
fn words(refusal: Refusal) -> Option<String> {
    let words = match refusal {
        Refusal::TooLong => "URL too long".to_owned(),
        Refusal::NonPrintable(at) => {
            format!("Invalid non-printable ASCII character in URL, '***' at position {at}.")
        }
        Refusal::Ipv4 => "Invalid IPv4 address: '***'".to_owned(),
        Refusal::Ipv6 => "Invalid IPv6 address: '***'".to_owned(),
        Refusal::Idna => "Invalid IDNA hostname: '***'".to_owned(),
        Refusal::Port => "Invalid port: '***'".to_owned(),
        Refusal::RelativePath(start) => {
            format!("Relative URLs cannot have a path starting with '{start}'")
        }
        Refusal::Undecided => return None,
    };
    Some(words)
}

/// `url`, as httpx's `repr` names it, without its user information: in
/// the quotes Python's `repr` writes the whole URL in.
fn masked(url: &str) -> String {
    let quote = python_repr(url).chars().next().unwrap_or('\'');
    let kept = python_repr(&without_user_information(url));
    if kept.starts_with(quote) {
        return kept;
    }
    let inside = kept
        .get(1..kept.len().saturating_sub(1))
        .unwrap_or_default();
    // Python quotes the whole URL, the part kept within it: where that part
    // alone takes the other quotes, a single quote it holds is escaped in
    // single ones.
    let inside = if quote == '\'' {
        inside.replace('\'', "\\'")
    } else {
        inside.to_owned()
    };
    format!("{quote}{inside}{quote}")
}

#[cfg(test)]
mod tests {
    use super::as_httpx_reads;

    /// What the HTTP client is handed in the environment of `name` set to
    /// `value`, or the words each post fails with.
    fn under(name: &str, value: &str) -> Result<Vec<(String, String)>, String> {
        as_httpx_reads(vec![(name.to_owned(), value.to_owned())])
    }

    fn handed(proxy: &str) -> Vec<(String, String)> {
        vec![("https_proxy".to_owned(), proxy.to_owned())]
    }

    // What httpx takes is handed to the client as httpx writes it again: a
    // port in its number, a name past ASCII in IDNA, with the root's dot it
    // ends on, each label on its own (a label of digits and letters beside
    // one written right to left); a SOCKS proxy, which the client refuses
    // in its own words. A port in digits past ASCII is not decided here:
    // the client reads the variable as it is.
    #[test]
    fn a_proxy_httpx_takes_is_handed_as_httpx_writes_it() {
        let taken = [
            (
                "http://user:pw@proxy.example:3128",
                "http://user:pw@proxy.example:3128",
            ),
            (
                "HTTP://User:p w@Proxy.Example:+80/a/../b",
                "http://User:p%20w@proxy.example:80/b",
            ),
            ("http://u:pw@127.0.0.1:-0", "http://u:pw@127.0.0.1:0"),
            ("http://u:pw@127.0.0.1:0_3128", "http://u:pw@127.0.0.1:3128"),
            ("http://u:pw@127.0.0.1: 3128", "http://u:pw@127.0.0.1:3128"),
            (
                "http://u:pw@\u{fc}.example.:3128",
                "http://u:pw@xn--tda.example.:3128",
            ),
            (
                "http://u:pw@\u{fc}\u{3002}example:3128",
                "http://u:pw@xn--tda.example:3128",
            ),
            (
                "http://u:pw@1a.\u{5e9}\u{5dc}\u{5d5}\u{5dd}.example:3128",
                "http://u:pw@1a.xn--9dbne9b.example:3128",
            ),
            (
                "http://u:pw@xn--bcher-kva.\u{fc}:3128",
                "http://u:pw@xn--bcher-kva.xn--tda:3128",
            ),
            (
                "http://u:pw@xn---tda.\u{fc}:3128",
                "http://u:pw@xn---tda.xn--tda:3128",
            ),
            ("socks5://proxy.example:1080", "socks5://proxy.example:1080"),
        ];
        for (written, proxy) in taken {
            assert_eq!(
                under("HTTPS_PROXY", written),
                Ok(handed(proxy)),
                "{written}"
            );
        }
        let undecided = "http://proxy.example:\u{ff13}128";
        assert_eq!(
            under("HTTPS_PROXY", undecided),
            Ok(vec![("HTTPS_PROXY".to_owned(), undecided.to_owned())])
        );
    }

    // A port Python's `int` does not read, a sign past ASCII that is no
    // number in it; a label IDNA 2008 refuses: one UTS 46 writes as another,
    // a symbol, an old Hangul jamo, a combining mark for symbols, and in
    // ASCII form one that decodes to a symbol or does not decode.
    #[test]
    fn a_proxy_httpx_refuses_past_ascii_is_refused_in_its_words() {
        let port = "Invalid port: '***'";
        let name = "Invalid IDNA hostname: '***'";
        let refused = [
            ("http://proxy.example:8\u{a0}0", port),
            ("http://proxy.example:\u{ff18}x", port),
            ("http://\u{ff50}roxy.example:3128", name),
            ("http://u\u{308}.example:3128", name),
            ("http://\u{2603}.example:3128", name),
            ("http://\u{1100}.example:3128", name),
            ("http://a\u{20d0}.example:3128", name),
            ("http://xn--n3h.\u{fc}:3128", name),
            ("http://xn--ls8h.\u{fc}:3128", name),
            ("http://xn--zz.\u{fc}:3128", name),
        ];
        for (written, words) in refused {
            assert_eq!(
                under("HTTPS_PROXY", written),
                Err(words.to_owned()),
                "{written}"
            );
        }
    }

    // The client reads the proxies and NO_PROXY httpx read: under a star,
    // none, and the variables as they are.
    #[test]
    fn the_client_reads_the_variables_httpx_read() {
        let variables = vec![
            ("REQUEST_METHOD".to_owned(), "GET".to_owned()),
            (
                "HTTP_PROXY".to_owned(),
                "http://ignored.example:1".to_owned(),
            ),
            ("all_proxy".to_owned(), "proxy.example:+3128".to_owned()),
            ("NO_PROXY".to_owned(), "example.org".to_owned()),
        ];
        let handed = vec![
            (
                "all_proxy".to_owned(),
                "http://proxy.example:3128".to_owned(),
            ),
            ("no_proxy".to_owned(), "example.org".to_owned()),
        ];
        assert_eq!(as_httpx_reads(variables), Ok(handed));
        let starred = vec![
            (
                "HTTPS_PROXY".to_owned(),
                "http://proxy.example:s3'cr".to_owned(),
            ),
            ("no_proxy".to_owned(), "example.org, *".to_owned()),
        ];
        assert_eq!(as_httpx_reads(starred.clone()), Ok(starred));
    }
}
