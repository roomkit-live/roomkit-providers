//! The words of a failure as the source says them, in its status and its
//! log: what they would give away of a URL's credentials left out, as
//! Python's `_failure_text` leaves it out. A URI or a proxy refused is
//! already worded without its user information where it is refused
//! (`Target::read`, `Proxy::read`).

use crate::user_information::without_urls_user_information;

/// urllib's words of a port that is no number, which it follows with the
/// port.
const PORT_NOT_A_NUMBER: &str = "Port could not be cast to integer value as";

/// urllib's words of a network location NFKC gives a delimiter, which
/// follow the network location itself.
const NFKC_REFUSED: &str = " contains invalid characters under NFKC normalization";

/// `words` as the source says them: the user information of each URL they
/// write left out, then the part of a URL urllib names in refusing it.
pub(super) fn said(words: &str) -> String {
    without_urllib_refusal(&without_urls_user_information(words))
}

/// `text` without the part of a URL urllib names when it cannot read it:
/// Python's `_without_urllib_refusal`. urllib reads the relay URL, a
/// redirect's and a proxy. A `/`, `?` or `#` in a password ends the
/// authority there, and a proxy written with no host reads its password as
/// the port: urllib names that piece where it is no number (`Port could
/// not be cast to integer value as 'se'`). A sign NFKC turns into a
/// delimiter (a fullwidth `＠`) makes it name the whole network location,
/// the password with it. Those two messages are rewritten, whichever URL
/// they name; any other text is left alone.
fn without_urllib_refusal(text: &str) -> String {
    if text.starts_with(PORT_NOT_A_NUMBER) {
        return format!("{PORT_NOT_A_NUMBER} '***'");
    }
    if text.starts_with("netloc ") && text.ends_with(NFKC_REFUSED) {
        return format!("netloc '***'{NFKC_REFUSED}");
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::said;

    #[test]
    fn a_failure_is_said_without_the_credentials_it_names() {
        let refused = "[Errno 111] Connect call failed ('127.0.0.1', 443)";
        let named = "netloc 'user:p\u{ff20}ss@relay.local' contains invalid characters under \
                     NFKC normalization";
        for (words, shown) in [
            (
                "Port could not be cast to integer value as 'se'",
                "Port could not be cast to integer value as '***'",
            ),
            (
                named,
                "netloc '***' contains invalid characters under NFKC normalization",
            ),
            (refused, refused),
            (
                "proxy rejected connection: Port could not be cast to integer value as 'se'",
                "proxy rejected connection: Port could not be cast to integer value as 'se'",
            ),
            (
                "cannot follow redirect to non-secure URI ws://u:a@s3cret@h/x",
                "cannot follow redirect to non-secure URI ws://h/x",
            ),
        ] {
            assert_eq!(said(words), shown, "{words}");
        }
    }
}
