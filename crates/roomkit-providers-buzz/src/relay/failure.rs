//! The words of a failure as the source says them, in its status and its
//! log: what they would give away of a URL's credentials left out, as
//! Python's `_failure_text` leaves it out. A URI or a proxy refused is
//! already worded without its user information where it is refused
//! (`Target::read`, `Proxy::read`).

use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

use crate::user_information::{without_urls_user_information, without_user_information};

/// The words of a URL parser's refusal that repeat the piece of the URL it
/// cannot read, which follows them as `repr()` writes it: urllib's port
/// that is no number, httpx's port (0.27 to 0.29), http.client's host where
/// a sign of it is a control character, httpx's address and its IDNA host.
/// httpx's words of a character it does not print are read apart
/// ([`NON_PRINTABLE`]).
const REFUSED_PIECES: [&str; 6] = [
    "Port could not be cast to integer value as ",
    "Invalid port: ",
    "URL can't contain control characters. ",
    "Invalid IPv4 address: ",
    "Invalid IPv6 address: ",
    "Invalid IDNA hostname: ",
];

/// httpx's words of a character of the URL it does not print, which
/// `, ` and the character follow, the name of the URL's component it
/// stands in and ` component` between them where httpx names one.
const NON_PRINTABLE: &str = "Invalid non-printable ASCII character in URL";

/// `ipaddress`'s words of a host in brackets in which no address reads,
/// which urllib raises: they follow the host as `repr()` writes it.
const NOT_AN_ADDRESS: &str = " does not appear to be an IPv4 or IPv6 address";

/// urllib's words of a network location NFKC gives a delimiter, which
/// follow the network location between bare quotes.
const NFKC_REFUSED: &str = " contains invalid characters under NFKC normalization";

/// http.client's words of a port that is no number, which it follows with
/// the port between bare quotes.
const NONNUMERIC_PORT: &str = "nonnumeric port: '";

/// httpx's words of a proxy whose scheme it does not take, which the
/// proxy's `repr()` and a closing parenthesis follow.
const UNKNOWN_PROXY_SCHEME: &str = "Unknown scheme for proxy URL URL(";

/// `words` as the source says them: the pieces of a URL a parser names in
/// refusing it masked, then the user information of each URL they write
/// left out.
pub(super) fn said(words: &str) -> String {
    without_urls_user_information(&without_refused_url_pieces(words))
}

/// `text` with each piece of a URL a parser repeats in refusing it written
/// `'***'`, the parser's words kept, wherever they stand and whatever URL
/// they name: Python's `without_refused_url_pieces`, its rules in its
/// order. An unencoded `/`, `?`, `#` or `@` in a password moves where the
/// parser cuts the URL, and the piece it refuses may be part of the
/// password. The pieces are masked before a URL's user information is left
/// out: an `@` of a password in one would read as the end of a URL's user
/// information.
fn without_refused_url_pieces(text: &str) -> String {
    let text = substituted(text, refused_piece);
    let text = without_refused_hosts(&text);
    let text = without_refused_network_locations(&text);
    let text = substituted(&text, nonnumeric_port);
    substituted(&text, refused_proxy_scheme)
}

/// `text` with what `matched` finds replaced, as Python's `re.sub`
/// replaces what a pattern matches: the leftmost match first, then the
/// leftmost past its end. `matched` reads the head of the text it is
/// given: the length of the match there and what replaces it.
fn substituted(text: &str, matched: fn(&str) -> Option<(usize, String)>) -> String {
    let mut said = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((at, length, written)) = rest.char_indices().find_map(|(at, _)| {
        let (length, written) = matched(rest.get(at..)?)?;
        Some((at, length, written))
    }) {
        said.push_str(rest.get(..at).unwrap_or_default());
        said.push_str(&written);
        rest = rest.get(at + length..).unwrap_or_default();
    }
    said.push_str(rest);
    said
}

/// At the head of `text`, the words of a refusal that repeat a piece of a
/// URL, then that piece: Python's `_REFUSED_URL_PIECE`. The words are
/// kept, the piece written `'***'`.
fn refused_piece(text: &str) -> Option<(usize, String)> {
    let words = refusal_words(text)?;
    let (_, piece) = repr_at(text.get(words..)?)?;
    Some((words + piece, format!("{}'***'", text.get(..words)?)))
}

/// The length of the words at the head of `text` that a piece of a URL
/// follows in a refusal: one of [`REFUSED_PIECES`], or [`NON_PRINTABLE`]
/// then `, `, a component's name and ` component` between them where it
/// names one. The name is what Python's `\w+` reads ([`is_python_word`]).
fn refusal_words(text: &str) -> Option<usize> {
    if let Some(words) = REFUSED_PIECES
        .iter()
        .find(|words| text.starts_with(**words))
    {
        return Some(words.len());
    }
    let after = text.strip_prefix(NON_PRINTABLE)?;
    let rest = match after.strip_prefix(' ') {
        Some(named) => {
            let name = named
                .find(|sign: char| !is_python_word(sign))
                .unwrap_or(named.len());
            if name == 0 {
                return None;
            }
            named.get(name..)?.strip_prefix(" component, ")?
        }
        None => after.strip_prefix(", ")?,
    };
    Some(text.len() - rest.len())
}

/// Whether Python's `\w` reads `sign`: a letter or a number of any script
/// (Unicode's `L` and `N` categories, what `str.isalnum()` takes), or `_`.
fn is_python_word(sign: char) -> bool {
    sign == '_'
        || matches!(
            sign.general_category_group(),
            GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number
        )
}

/// `text` with each host urllib names as no address written `'***'`:
/// Python's `_without_not_an_address`. Credentials in brackets
/// (`ws://[user:s3cret]`), or a password's tail after an unencoded `@` and
/// `[` (`ws://user:p@[ss:s3cret]`), read as a host in brackets, which
/// urllib repeats as `repr()` writes it where no address reads in it
/// (`'user:s3cret' does not appear to be an IPv4 or IPv6 address`): the
/// leftmost string `repr()` writes that ends right before
/// [`NOT_AN_ADDRESS`] is masked.
///
/// Each quote is read once (RMK-2526). A quote within a string read from
/// an earlier quote of its kind is one that string escaped: the string read
/// from it ends where that one does, and is not read again.
fn without_refused_hosts(text: &str) -> String {
    let mut said = String::with_capacity(text.len());
    let mut kept = 0;
    // For each quote, where the last string read from one of its kind ends.
    let (mut single, mut double) = (0, 0);
    let mut from = 0;
    while let Some((start, quote)) = text.get(from..).and_then(|rest| {
        rest.char_indices()
            .find(|&(_, sign)| matches!(sign, '\'' | '"'))
            .map(|(at, quote)| (from + at, quote))
    }) {
        from = start + 1;
        let read_to = if quote == '\'' {
            &mut single
        } else {
            &mut double
        };
        if start < *read_to {
            continue;
        }
        let closing = start + repr_head(text.get(start..).unwrap_or_default(), quote);
        *read_to = closing;
        let named = text
            .get(closing..)
            .and_then(|rest| rest.strip_prefix(quote)?.strip_prefix(NOT_AN_ADDRESS));
        if named.is_some() {
            said.push_str(text.get(kept..start).unwrap_or_default());
            said.push_str("'***'");
            said.push_str(NOT_AN_ADDRESS);
            kept = closing + quote.len_utf8() + NOT_AN_ADDRESS.len();
            from = kept;
        }
    }
    said.push_str(text.get(kept..).unwrap_or_default());
    said
}

/// `text` with urllib's refusal of a network location NFKC gives a
/// delimiter (a fullwidth `＠`) masked: Python's
/// `_without_nfkc_refused_netloc`. urllib writes the network location, a
/// password with it, between bare quotes, whatever it holds: from
/// `netloc '` up to the last quote [`NFKC_REFUSED`] follows on its line, as
/// Python's `.*` reads no line feed.
///
/// Each line is read once (RMK-2526): a `netloc '` the words follow nowhere
/// after it on its line leaves none after it there to mask.
fn without_refused_network_locations(text: &str) -> String {
    const NETLOC: &str = "netloc '";
    let closing_words = format!("'{NFKC_REFUSED}");
    let mut said = String::with_capacity(text.len());
    let mut kept = 0;
    let mut from = 0;
    while let Some(found) = text
        .get(from..)
        .and_then(|rest| rest.find(NETLOC))
        .map(|at| from + at)
    {
        let netloc = found + NETLOC.len();
        let line_end = text
            .get(netloc..)
            .and_then(|rest| rest.find('\n'))
            .map_or(text.len(), |at| netloc + at);
        let closing = text
            .get(netloc..line_end)
            .and_then(|line| line.rfind(closing_words.as_str()));
        let Some(closing) = closing else {
            from = line_end;
            continue;
        };
        said.push_str(text.get(kept..found).unwrap_or_default());
        said.push_str(NETLOC);
        said.push_str("***");
        said.push_str(&closing_words);
        kept = netloc + closing + closing_words.len();
        from = kept;
    }
    said.push_str(text.get(kept..).unwrap_or_default());
    said
}

/// At the head of `text`, http.client's refusal of a port that is no
/// number: Python's `_NONNUMERIC_PORT`. A proxy written with no host has
/// its password read as the port, which http.client writes between bare
/// quotes, whatever it holds: a quote, a closing backslash, a line feed.
/// Nothing follows it in the refusal, so the port runs to the last quote
/// of the text; with no quote after the words, nothing is masked.
fn nonnumeric_port(text: &str) -> Option<(usize, String)> {
    let closing = text.strip_prefix(NONNUMERIC_PORT)?.rfind('\'')?;
    Some((
        NONNUMERIC_PORT.len() + closing + 1,
        format!("{NONNUMERIC_PORT}***'"),
    ))
}

/// At the head of `text`, httpx's refusal of a proxy whose scheme it does
/// not take, which names the proxy as `repr()` writes it: Python's
/// `_UNKNOWN_PROXY_SCHEME`. httpx masks a password it read as one, not the
/// rest of a password an unencoded `/`, `?` or `#` cut the authority on
/// (`ftp://user:s3/cret@proxy`): the proxy is named without its user
/// information ([`without_user_information`]), read between its quotes as
/// written, its escapes with it.
fn refused_proxy_scheme(text: &str) -> Option<(usize, String)> {
    let proxy = text.strip_prefix(UNKNOWN_PROXY_SCHEME)?;
    let (quote, length) = repr_at(proxy)?;
    proxy.get(length..)?.strip_prefix(')')?;
    let named = without_user_information(proxy.get(1..length - 1)?);
    Some((
        UNKNOWN_PROXY_SCHEME.len() + length + 1,
        format!("{UNKNOWN_PROXY_SCHEME}{quote}{named}{quote})"),
    ))
}

/// The string `repr()` writes at the head of `text`, in either quote: its
/// quote and its length ([`repr_length`]).
fn repr_at(text: &str) -> Option<(char, usize)> {
    let quote = text
        .chars()
        .next()
        .filter(|sign| matches!(sign, '\'' | '"'))?;
    Some((quote, repr_length(text, quote)?))
}

/// The length of the string `repr()` writes at the head of `text`, which
/// opens with `quote`: up to the next `quote` no backslash escapes
/// ([`repr_head`]); `None` where no such string stands there.
fn repr_length(text: &str, quote: char) -> Option<usize> {
    let head = repr_head(text, quote);
    text.get(head..)?
        .starts_with(quote)
        .then(|| head + quote.len_utf8())
}

/// Where the string `repr()` writes at the head of `text`, which opens
/// with `quote`, stops: at the next `quote` no backslash escapes, which
/// closes it; else at a backslash that escapes nothing (before a line
/// feed, or last), or at the end of `text`, where nothing closes it. A
/// backslash escapes any sign but a line feed, as Python's `\\.` does.
fn repr_head(text: &str, quote: char) -> usize {
    let mut signs = text.char_indices().skip(1);
    while let Some((at, sign)) = signs.next() {
        if sign == quote {
            return at;
        }
        if sign == '\\' && !matches!(signs.next(), Some((_, escaped)) if escaped != '\n') {
            return at;
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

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
                "proxy rejected connection: Port could not be cast to integer value as '***'",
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
            // The leftmost string that ends right before the words.
            (
                "x'a'b' does not appear to be an IPv4 or IPv6 address",
                "x'a'***' does not appear to be an IPv4 or IPv6 address",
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

    // Python's `_REFUSED_URL_PIECE`: each refusal that repeats a piece of a
    // URL, wherever its words stand, the piece in either quote.
    #[test]
    fn a_refused_piece_of_a_url_is_said_masked_wherever_it_stands() {
        for (words, shown) in [
            ("relay: Invalid port: 's3cr'", "relay: Invalid port: '***'"),
            (
                "Port could not be cast to integer value as 'se', then 'x'",
                "Port could not be cast to integer value as '***', then 'x'",
            ),
            (
                r"relay: URL can't contain control characters. 'h:s3\x01' (found at least '\x01')",
                r"relay: URL can't contain control characters. '***' (found at least '\x01')",
            ),
            (
                "relay: Invalid IPv4 address: '1.2.3.s3c'",
                "relay: Invalid IPv4 address: '***'",
            ),
            (
                "relay: Invalid IPv6 address: \"[::s3'c]\"",
                "relay: Invalid IPv6 address: '***'",
            ),
            (
                "relay: Invalid IDNA hostname: 'xn--s3c'",
                "relay: Invalid IDNA hostname: '***'",
            ),
            (
                r"relay: Invalid non-printable ASCII character in URL, '\x01' at position 3.",
                "relay: Invalid non-printable ASCII character in URL, '***' at position 3.",
            ),
            (
                r"relay: Invalid non-printable ASCII character in URL path component, '\x01' at 3.",
                "relay: Invalid non-printable ASCII character in URL path component, '***' at 3.",
            ),
            // The component's name is what Python's `\w+` reads: letters
            // and numbers of any script, `_`, no mark.
            (
                "relay: Invalid non-printable ASCII character in URL chemin_\u{e9} component, 'x'",
                "relay: Invalid non-printable ASCII character in URL chemin_\u{e9} component, '***'",
            ),
            (
                "relay: Invalid non-printable ASCII character in URL a\u{93e} component, 'x'",
                "relay: Invalid non-printable ASCII character in URL a\u{93e} component, 'x'",
            ),
            // Masked before a URL's user information is left out.
            ("Invalid port: 'ws://u:p@h'", "Invalid port: '***'"),
            // No string as repr() writes one follows the words.
            ("Invalid port: s3cr", "Invalid port: s3cr"),
            (
                "relay: Invalid port: 's3\\\ncr'",
                "relay: Invalid port: 's3\\\ncr'",
            ),
        ] {
            assert_eq!(said(words), shown, "{words}");
        }
    }

    // Python's `_NFKC_REFUSED_NETLOC`: wherever the words stand, up to the
    // last quote they follow on the line.
    #[test]
    fn a_network_location_refused_under_nfkc_is_said_masked_wherever_it_stands() {
        let refused = "contains invalid characters under NFKC normalization";
        let masked = format!("netloc '***' {refused}");
        for (words, shown) in [
            (
                format!("relay: netloc 'u:p\u{ff20}h' {refused}"),
                format!("relay: {masked}"),
            ),
            (
                format!("netloc 'a' {refused}, then"),
                format!("{masked}, then"),
            ),
            (
                format!("netloc 'a' {refused}\nnetloc 'b' {refused}"),
                format!("{masked}\n{masked}"),
            ),
            // No line feed within, and the network location between quotes.
            (
                format!("netloc 'a\nb' {refused}"),
                format!("netloc 'a\nb' {refused}"),
            ),
            (format!("netloc x {refused}"), format!("netloc x {refused}")),
        ] {
            assert_eq!(said(&words), shown, "{words}");
        }
    }

    // Python's `_UNKNOWN_PROXY_SCHEME`: httpx masks a password it read as
    // one, not the rest of one an unencoded `/`, `?` or `#` cut the
    // authority on; the proxy is named without its user information.
    #[test]
    fn a_proxy_whose_scheme_is_refused_is_said_without_its_user_information() {
        let refused = "Unknown scheme for proxy URL URL(";
        for (words, shown) in [
            (
                format!("{refused}'ftp://user:s3/cret@proxy:3128')"),
                format!("{refused}'ftp://proxy:3128')"),
            ),
            (
                format!("post: {refused}'user:s3cret@proxy') then"),
                format!("post: {refused}'proxy') then"),
            ),
            (
                format!("{refused}\"ftp://u:s3'c/ret@proxy\")"),
                format!("{refused}\"ftp://proxy\")"),
            ),
            (
                format!(r"{refused}'ftp://u:s3\'c/ret@p')"),
                format!("{refused}'ftp://p')"),
            ),
            (
                format!("{refused}'ftp://proxy.example:3128')"),
                format!("{refused}'ftp://proxy.example:3128')"),
            ),
            // No parenthesis closes the proxy.
            (
                format!("{refused}'u:s3/c@p'"),
                format!("{refused}'u:s3/c@p'"),
            ),
        ] {
            assert_eq!(said(&words), shown, "{words}");
        }
    }

    // Each took seconds, a match tried at each sign reading to the end of
    // the line or of the text, the square of its length (RMK-2526):
    // "netloc '" repeated on a line the refusal's words do not end, and a
    // quote then escaped quotes no quote closes. Each is now read once.
    #[test]
    fn a_long_text_is_said_in_a_time_its_length_bounds() {
        let slow: Vec<_> = [
            "netloc '".repeat(15_000),
            format!("'{}", "\\'".repeat(20_000)),
        ]
        .into_iter()
        .filter_map(|words| {
            let started = Instant::now();
            assert_eq!(said(&words), words);
            let took = started.elapsed();
            (took >= Duration::from_millis(500)).then(|| (words.get(..16).map(str::to_owned), took))
        })
        .collect();
        assert!(slow.is_empty(), "{slow:?}");
    }
}
