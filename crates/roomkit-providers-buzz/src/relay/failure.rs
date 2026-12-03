//! The words of a failure as the source says them, in its status and its
//! log: what they would give away of a URL's credentials left out, as
//! Python's `_failure_text` leaves it out. A URI or a proxy refused is
//! already worded without its user information where it is refused
//! (`Target::read`, `Proxy::read`).

use super::url::Split;
use crate::user_information::without_urls_user_information;

/// urllib's words of a port that is no number, which it follows with the
/// port.
const PORT_NOT_A_NUMBER: &str = "Port could not be cast to integer value as";

/// `words` as the source says them: the user information of each URL they
/// write left out, then the piece of `relay_url`'s password urllib names
/// as its port.
pub(super) fn said(words: &str, relay_url: &str) -> String {
    without_port_piece(&without_urls_user_information(words), relay_url)
}

/// `text` without the piece of `relay_url`'s password urllib names as its
/// port. A `/`, `?` or `#` in the password ends the authority there, and
/// urllib reads what follows the password's `:` as the port, which it
/// names where it is no number: `Port could not be cast to integer value
/// as 'se'`. Only that message, as urllib words it for the configured URL,
/// is rewritten; where the URL's port reads, the text is left alone.
fn without_port_piece(text: &str, relay_url: &str) -> String {
    let named = Split::of(relay_url, "")
        .and_then(|split| split.port())
        .err();
    match named {
        Some(named) if named.starts_with(PORT_NOT_A_NUMBER) => {
            text.replace(&named, &format!("{PORT_NOT_A_NUMBER} '***'"))
        }
        _ => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::said;

    #[test]
    fn a_failure_is_said_without_the_credentials_it_names() {
        let port = "Port could not be cast to integer value as 'se'";
        let refused = "[Errno 111] Connect call failed ('127.0.0.1', 443)";
        let redirected = "cannot follow redirect to non-secure URI ws://u:a@s3cret@h/x";
        for (words, relay_url, shown) in [
            (
                port,
                "wss://user:se/s3cret@relay.local",
                "Port could not be cast to integer value as '***'",
            ),
            (refused, "wss://relay.local:443/a@b", refused),
            (port, "wss://relay.local:443/a@b", port),
            (
                redirected,
                "wss://h/",
                "cannot follow redirect to non-secure URI ws://h/x",
            ),
        ] {
            assert_eq!(said(words, relay_url), shown, "{relay_url}");
        }
    }
}
