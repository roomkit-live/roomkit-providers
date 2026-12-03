//! What a post fails with where httpx, which buzzkit builds its client with
//! at each post, refuses a proxy the environment names: httpx's words, as
//! RoomKit's provider gives them (`without_refused_url_pieces`), the piece
//! of the URL they repeat written `'***'` and a proxy whose scheme httpx
//! refuses named without its user information. Nothing of a password is
//! written: the one piece of a URL left is what follows the last `@` of a
//! proxy whose scheme httpx refuses.
//!
//! httpx reads the proxies urllib reads of the environment
//! ([`proxy_variables`]): `http`'s, then `https`'s, then `all`'s, each with
//! `http://` written before it where it names no scheme; the first it
//! refuses fails the client. A star among the entries of `NO_PROXY` leaves
//! every proxy unread.

use roomkit_core::rules::python_repr;
use roomkit_providers_client::proxy_variables;

use super::httpx_url::{self, Refusal};
use crate::json::python_strip;
use crate::user_information::without_user_information;

/// The schemes of a proxy httpx takes.
const PROXY_SCHEMES: [&str; 4] = ["http", "https", "socks5", "socks5h"];

/// What each post fails with in the environment of `variables`, where
/// httpx refuses a proxy they name; `None` where it takes each, or refuses
/// one in words not written here (a port that holds a sign past ASCII).
pub(super) fn refusal(variables: impl IntoIterator<Item = (String, String)>) -> Option<String> {
    let named = proxy_variables(variables);
    let exempted = named.get("no").map_or("", String::as_str);
    if exempted.split(',').any(|entry| python_strip(entry) == "*") {
        return None;
    }
    for scheme in ["http", "https", "all"] {
        let Some(written) = named.get(scheme) else {
            continue;
        };
        let url = if written.contains("://") {
            written.clone()
        } else {
            format!("http://{written}")
        };
        if let Err(said) = refused(&url) {
            return said;
        }
    }
    None
}

/// Whether httpx takes `url` as a proxy's.
///
/// # Errors
///
/// The words of its refusal, or `None` where it is not decided here.
fn refused(url: &str) -> Result<(), Option<String>> {
    let read = httpx_url::read(url).map_err(words)?;
    if PROXY_SCHEMES.contains(&read.scheme.as_str()) {
        return Ok(());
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
    use super::refusal;

    fn under(name: &str, value: &str) -> Option<String> {
        refusal([(name.to_owned(), value.to_owned())])
    }

    // What httpx takes is no refusal: a proxy it reads, a SOCKS one (the
    // HTTP client refuses it in its own words), a name past ASCII that ends
    // on the root's dot or holds an ideographic one, and a port Python's
    // `int` may read, in digits past ASCII, which is not decided here.
    #[test]
    fn a_proxy_httpx_may_take_is_refused_in_no_words_of_httpx() {
        let taken = [
            "http://user:pw@proxy.example:3128",
            "socks5://proxy.example:1080",
            "http://u:pw@\u{fc}.example.:3128",
            "http://u:pw@\u{fc}\u{3002}example:3128",
            "http://proxy.example:\u{ff13}128",
        ];
        for written in taken {
            assert_eq!(under("HTTPS_PROXY", written), None, "{written}");
        }
    }

    // A port Python's `int` does not read, a sign past ASCII that is no
    // number in it; a label IDNA 2008 refuses that UTS 46 writes as another.
    #[test]
    fn a_proxy_httpx_refuses_past_ascii_is_refused_in_its_words() {
        let port = "Invalid port: '***'";
        let name = "Invalid IDNA hostname: '***'";
        let refused = [
            ("http://proxy.example:8\u{a0}0", port),
            ("http://proxy.example:\u{ff18}x", port),
            ("http://\u{ff50}roxy.example:3128", name),
            ("http://u\u{308}.example:3128", name),
        ];
        for (written, words) in refused {
            let said = under("HTTPS_PROXY", written);
            assert_eq!(said.as_deref(), Some(words), "{written}");
        }
    }
}
