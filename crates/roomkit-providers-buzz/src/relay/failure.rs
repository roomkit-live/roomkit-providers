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

/// `ipaddress`'s words of a host in brackets in which no address reads,
/// which urllib raises: they follow the host as `repr()` writes it.
const NOT_AN_ADDRESS: &str = " does not appear to be an IPv4 or IPv6 address";

/// http.client's words of a port that is no number, which it follows with
/// the port between bare quotes.
const NONNUMERIC_PORT: &str = "nonnumeric port: '";

/// `words` as the source says them: a host urllib names as no address and
/// a port http.client names as no number masked, the user information of
/// each URL they write left out, then the part of a URL urllib names in
/// refusing it. The pieces are masked first, as Python masks a refused
/// piece before it leaves user information out: an `@` of a password in
/// one would read as the end of a URL's user information.
pub(super) fn said(words: &str) -> String {
    let masked = without_nonnumeric_port(&without_address_refusal(words));
    without_urllib_refusal(&without_urls_user_information(&masked))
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

/// `text` with each host urllib names as no address written `'***'`:
/// Python's `_NOT_AN_ADDRESS`. Credentials in brackets
/// (`ws://[user:s3cret]`), or a password's tail after an unencoded `@` and
/// `[` (`ws://user:p@[ss:s3cret]`), read as a host in brackets, which
/// urllib repeats where no address reads in it (`'user:s3cret' does not
/// appear to be an IPv4 or IPv6 address`). Wherever the words stand, the
/// leftmost string written as `repr()` writes one that ends right before
/// them is masked, as Python's pattern finds it.
fn without_address_refusal(text: &str) -> String {
    let mut said = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = refused_host(rest) {
        said.push_str(before);
        said.push_str("'***'");
        said.push_str(NOT_AN_ADDRESS);
        rest = after;
    }
    said.push_str(rest);
    said
}

/// `text` with the port http.client names as no number written `'***'`:
/// Python's `_NONNUMERIC_PORT`. A proxy written with no host has its
/// password read as the port, which http.client writes between bare quotes,
/// whatever it holds: a quote, a closing backslash, a line feed. Nothing
/// follows it in the refusal, so the port runs to the last quote of the
/// text; with no quote after the words, nothing is masked.
fn without_nonnumeric_port(text: &str) -> String {
    let Some((before, after)) = text.split_once(NONNUMERIC_PORT) else {
        return text.to_owned();
    };
    let Some((_, rest)) = after.rsplit_once('\'') else {
        return text.to_owned();
    };
    format!("{before}{NONNUMERIC_PORT}***'{rest}")
}

/// The leftmost host named as no address in `text`: what stands before its
/// `repr()`, and what follows the [`NOT_AN_ADDRESS`] words after it.
fn refused_host(text: &str) -> Option<(&str, &str)> {
    text.char_indices()
        .filter(|&(_, sign)| sign == '\'' || sign == '"')
        .find_map(|(start, quote)| {
            let host = text.get(start..)?;
            let after = host.get(repr_length(host, quote)?..)?;
            Some((text.get(..start)?, after.strip_prefix(NOT_AN_ADDRESS)?))
        })
}

/// The length of the string `repr()` writes at the head of `text`, which
/// opens with `quote`: up to the next `quote` no backslash escapes. A
/// backslash escapes any sign but a line feed, as Python's `\\.` does;
/// `None` where no such string stands there.
fn repr_length(text: &str, quote: char) -> Option<usize> {
    let mut signs = text.char_indices().skip(1);
    while let Some((at, sign)) = signs.next() {
        if sign == quote {
            return Some(at + sign.len_utf8());
        }
        if sign == '\\' && !matches!(signs.next(), Some((_, escaped)) if escaped != '\n') {
            return None;
        }
    }
    None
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

    #[test]
    fn a_host_named_as_no_address_is_said_masked() {
        let masked = "'***' does not appear to be an IPv4 or IPv6 address";
        for (words, shown) in [
            (
                "'user:s3cret' does not appear to be an IPv4 or IPv6 address",
                masked,
            ),
            // repr() writes a host that holds a quote between the other.
            (
                "\"user:s3c'ret\" does not appear to be an IPv4 or IPv6 address",
                masked,
            ),
            (
                r"'u:s3\'c\\ret' does not appear to be an IPv4 or IPv6 address",
                masked,
            ),
            (
                "proxy: 'u:s3cret' does not appear to be an IPv4 or IPv6 address, then 'x'",
                "proxy: '***' does not appear to be an IPv4 or IPv6 address, then 'x'",
            ),
            // A quote before the host's that opens no string ending there.
            (
                "can't: 'u:s3cret' does not appear to be an IPv4 or IPv6 address",
                "can't: '***' does not appear to be an IPv4 or IPv6 address",
            ),
            (
                "'a' does not appear to be an IPv4 or IPv6 address; \
                 'b' does not appear to be an IPv4 or IPv6 address",
                "'***' does not appear to be an IPv4 or IPv6 address; \
                 '***' does not appear to be an IPv4 or IPv6 address",
            ),
            // No string as repr() writes one ends before the words.
            (
                "u:s3cret' does not appear to be an IPv4 or IPv6 address",
                "u:s3cret' does not appear to be an IPv4 or IPv6 address",
            ),
            (
                "'u:s3\\\ncret' does not appear to be an IPv4 or IPv6 address",
                "'u:s3\\\ncret' does not appear to be an IPv4 or IPv6 address",
            ),
            (
                "IPvFuture address is invalid",
                "IPvFuture address is invalid",
            ),
            // Masked before a URL's user information is left out.
            (
                "see h://u:'p@x' does not appear to be an IPv4 or IPv6 address",
                "see h://u:'***' does not appear to be an IPv4 or IPv6 address",
            ),
        ] {
            assert_eq!(said(words), shown, "{words}");
        }
    }

    #[test]
    fn a_port_named_as_no_number_is_said_masked() {
        let masked = "nonnumeric port: '***'";
        for (words, shown) in [
            ("nonnumeric port: 's3cret'", masked),
            // http.client writes the port between bare quotes.
            ("nonnumeric port: 's3c'ret'", masked),
            (r"nonnumeric port: 's3cret\'", masked),
            ("nonnumeric port: 's3c\nret'", masked),
            (
                "restricted: nonnumeric port: 'p'ss'",
                "restricted: nonnumeric port: '***'",
            ),
            // No quote closes the port.
            ("nonnumeric port: 's3cret", "nonnumeric port: 's3cret"),
            ("nonnumeric port: s3cret", "nonnumeric port: s3cret"),
        ] {
            assert_eq!(said(words), shown, "{words}");
        }
    }
}
