//! A URL as httpx 0.29 reads it (`httpx._urlparse.urlparse`), which
//! buzzkit's client reads each proxy the environment names with at each
//! post: what it refuses, in the order it checks it, and the parts it
//! writes again of a URL it takes, each normalized as httpx normalizes it.
//!
//! Two readings are not httpx's own. A name past ASCII is written by the
//! HTTP client's reading of Python's IDNA codec
//! ([`idna_encoded`](roomkit_providers_client::idna_encoded)), which holds
//! the codec's rules as far as the client does: a name that breaks one it
//! does not hold (a middle dot out of its context) is written where httpx
//! refuses it, and four marks in a label written right to left are refused
//! where httpx writes it. And a port whose signs past ASCII are all
//! numbers, which Python's `int` reads where they are decimal digits, is
//! left undecided.

use self::host::host_of;
use self::port::port_of;
use crate::relay::quoted;

mod host;
mod port;

/// The most characters of a URL httpx reads.
const LONGEST: usize = 65_536;

/// The signs httpx writes as they are in each part, beside the unreserved
/// ones: those of printable ASCII it does not encode there.
const USERINFO_SAFE: &str = "!$%&'()*+,:";
const PATH_SAFE: &str = "!$%&'()*+,/:;=@[\\]^|";
const QUERY_SAFE: &str = "!$%&'()*+,/:;=?@[\\]^`{|}";
const FRAGMENT_SAFE: &str = "!#$%&'()*+,/:;=?@[\\]^{|}";

/// What httpx refuses of a URL, in the order it checks it. None of them
/// holds a piece of the URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    /// More than 65,536 characters.
    TooLong,
    /// An ASCII control character, at this place among the characters.
    NonPrintable(usize),
    /// Four numbers between dots that are no IPv4 address.
    Ipv4,
    /// A host in brackets that is no IPv6 address.
    Ipv6,
    /// A name past ASCII that IDNA does not write.
    Idna,
    /// A port Python's `int` does not read.
    Port,
    /// A URL of neither a scheme nor an authority whose path starts with
    /// this.
    RelativePath(&'static str),
    /// A port whose signs past ASCII are all numbers: whether httpx reads
    /// it is not decided here.
    Undecided,
}

/// A URL httpx takes, each part as it writes it again. It holds the user
/// information whole, and is never formatted.
pub(super) struct Url {
    /// The scheme, in lower case; empty when the URL names none.
    pub(super) scheme: String,
    userinfo: String,
    host: String,
    /// The port, in Python's digits, unless it is its scheme's own.
    port: Option<String>,
    path: String,
    query: Option<String>,
    fragment: Option<String>,
}

/// The parts of a URL as httpx's two patterns split it (`URL_REGEX`, then
/// `AUTHORITY_REGEX` on the authority), as written.
struct Parts<'u> {
    scheme: &'u str,
    userinfo: &'u str,
    host: &'u str,
    port: &'u str,
    path: &'u str,
    query: Option<&'u str>,
    fragment: Option<&'u str>,
}

/// `text` cut before the first of `ends`, or whole.
fn cut_at<'t>(text: &'t str, ends: &[char]) -> (&'t str, &'t str) {
    let end = text.find(ends).unwrap_or(text.len());
    text.split_at_checked(end).unwrap_or((text, ""))
}

impl<'u> Parts<'u> {
    fn of(url: &'u str) -> Self {
        let (scheme, rest) = scheme_of(url);
        let (authority, rest) = match rest.strip_prefix("//") {
            Some(after) => cut_at(after, &['/', '?', '#']),
            None => ("", rest),
        };
        let (path, rest) = cut_at(rest, &['?', '#']);
        let (query, rest) = match rest.strip_prefix('?') {
            Some(after) => {
                let (query, rest) = cut_at(after, &['#']);
                (Some(query), rest)
            }
            None => (None, rest),
        };
        // The user information runs to the last `@`.
        let (userinfo, after) = authority.rsplit_once('@').unwrap_or(("", authority));
        let (host, port) = host_and_port(after);
        Self {
            scheme,
            userinfo,
            host,
            port,
            path,
            query,
            fragment: rest.strip_prefix('#'),
        }
    }
}

/// The scheme `text` starts with and what follows its colon: a letter,
/// then letters, digits, `+`, `.` and `-`, up to a colon. A text that
/// starts with a colon has an empty scheme; any other has none.
fn scheme_of(text: &str) -> (&str, &str) {
    let in_a_scheme = |byte: &u8| byte.is_ascii_alphanumeric() || b"+.-".contains(byte);
    let named = text.bytes().next().is_some_and(|b| b.is_ascii_alphabetic());
    let length = if named {
        text.bytes().take_while(in_a_scheme).count()
    } else {
        0
    };
    let (scheme, rest) = text.split_at_checked(length).unwrap_or(("", text));
    match rest.strip_prefix(':') {
        Some(after) => (scheme, after),
        None => ("", text),
    }
}

/// The host and the port of an authority after its user information: a
/// host in brackets runs to the last bracket, any other to the first
/// colon; the port is what follows, after one colon.
fn host_and_port(text: &str) -> (&str, &str) {
    let bracketed = text.starts_with('[').then(|| text.rfind(']')).flatten();
    let end = match bracketed {
        Some(at) => at.saturating_add(1),
        None => text.find(':').unwrap_or(text.len()),
    };
    let (host, rest) = text.split_at_checked(end).unwrap_or((text, ""));
    (host, rest.strip_prefix(':').unwrap_or(rest))
}

/// `path` without its `.` and `..` segments: httpx's `normalize_path`.
fn without_dot_segments(path: &str) -> String {
    let segments: Vec<&str> = path.split('/').collect();
    if !segments
        .iter()
        .any(|segment| matches!(*segment, "." | ".."))
    {
        return path.to_owned();
    }
    let mut kept: Vec<&str> = Vec::with_capacity(segments.len());
    for segment in segments {
        match segment {
            "." => {}
            ".." => {
                if kept != [""] {
                    kept.pop();
                }
            }
            _ => kept.push(segment),
        }
    }
    kept.join("/")
}

/// `url` as httpx reads it.
///
/// # Errors
///
/// What httpx refuses of it, the first it checks.
pub(super) fn read(url: &str) -> Result<Url, Refusal> {
    if url.chars().count() > LONGEST {
        return Err(Refusal::TooLong);
    }
    let printable = |c: char| !c.is_ascii() || (' '..='~').contains(&c);
    if let Some(at) = url.chars().position(|c| !printable(c)) {
        return Err(Refusal::NonPrintable(at));
    }
    let parts = Parts::of(url);
    let host = host_of(parts.host)?;
    let port = port_of(parts.port, parts.scheme)?;
    let has_scheme = !parts.scheme.is_empty();
    let has_authority = !parts.userinfo.is_empty() || !host.is_empty() || port.is_some();
    if !has_scheme && !has_authority {
        for start in ["//", ":"] {
            if parts.path.starts_with(start) {
                return Err(Refusal::RelativePath(start));
            }
        }
    }
    let path = if has_scheme || has_authority {
        without_dot_segments(parts.path)
    } else {
        parts.path.to_owned()
    };
    Ok(Url {
        scheme: parts.scheme.to_ascii_lowercase(),
        userinfo: quoted(parts.userinfo, USERINFO_SAFE),
        host,
        port,
        path: quoted(&path, PATH_SAFE),
        query: parts.query.map(|query| quoted(query, QUERY_SAFE)),
        fragment: parts
            .fragment
            .map(|fragment| quoted(fragment, FRAGMENT_SAFE)),
    })
}

impl Url {
    /// The URL httpx's `repr` of it quotes: a password written `[secure]`.
    pub(super) fn shown(&self) -> String {
        let userinfo = match self.userinfo.split_once(':') {
            Some((user, _)) => format!("{user}:[secure]"),
            None => self.userinfo.clone(),
        };
        self.written_with(&userinfo)
    }

    /// The URL as httpx writes it again (`str()`), its user information
    /// whole: what the HTTP client is handed in place of the proxy's
    /// variable. It may hold a password, and is never formatted.
    pub(super) fn dialed(&self) -> String {
        self.written_with(&self.userinfo)
    }

    /// The URL, `userinfo` written in place of its user information.
    fn written_with(&self, userinfo: &str) -> String {
        let authority = self.authority_with(userinfo);
        let mut url = String::new();
        if !self.scheme.is_empty() {
            url.push_str(&self.scheme);
            url.push(':');
        }
        if !authority.is_empty() {
            url.push_str("//");
            url.push_str(&authority);
        }
        url.push_str(&self.path);
        if let Some(query) = &self.query {
            url.push('?');
            url.push_str(query);
        }
        if let Some(fragment) = &self.fragment {
            url.push('#');
            url.push_str(fragment);
        }
        url
    }

    /// The authority, `userinfo` written in place of its user information:
    /// an IPv6 address in brackets, a port httpx kept after a colon.
    fn authority_with(&self, userinfo: &str) -> String {
        let mut authority = String::new();
        if !userinfo.is_empty() {
            authority.push_str(userinfo);
            authority.push('@');
        }
        if self.host.contains(':') {
            authority.push('[');
            authority.push_str(&self.host);
            authority.push(']');
        } else {
            authority.push_str(&self.host);
        }
        if let Some(port) = &self.port {
            authority.push(':');
            authority.push_str(port);
        }
        authority
    }
}
