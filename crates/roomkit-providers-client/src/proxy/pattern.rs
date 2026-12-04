//! What a proxy variable holds, read as the URL class of Python's client
//! reads it (httpx2's `URL` and `URLPattern`): the URL of a proxy, and the
//! pattern of the endpoints a rule applies to.
//!
//! The reading is httpx2 2.17's, quirks included, so that the same
//! environment sends the same requests through the same proxies: a
//! pattern's own port is dropped only under a scheme written in lower case,
//! a star stands for other names at the start of a host alone, an address
//! whose whole path is the length of a prefix (`all://10.0.0.0/8`,
//! `all://[fd00::]/8`) is a range.
//!
//! One point is this client's own. An endpoint is compared as the HTTP
//! client dials it, where Python compares the text of its URL: the client
//! has one writing for an address, so a pattern that names an IPv4 address
//! written short (`127.1`), or a range, applies to the address an endpoint
//! written short stands for.

use std::cmp::Reverse;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use self::range::{Network, network_of};

mod range;

/// The most characters of a URL Python's client reads.
const LONGEST: usize = 65_536;

/// A text of a proxy variable that does not read, and why: which decides
/// what becomes of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unread {
    /// Python's URL class refuses it (`InvalidURL`): Python's client drops
    /// such an entry of `NO_PROXY` and keeps the others, and refuses such a
    /// proxy.
    Invalid,
    /// Python's client fails otherwise when it is built (a name its IDNA
    /// codec does not decode), or reads it where this one does not: no
    /// client is built.
    Unbuilt,
}

/// A host as written in a proxy variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Host {
    /// None is written.
    Absent,
    /// A name or an IPv4 address, in lower case.
    Name(String),
    /// An IPv6 address, written in brackets, and the length it was written
    /// in.
    V6(Ipv6Addr, usize),
    /// An IPv6 address with a zone, written in brackets, as Python's client
    /// reads it: the `%25` before the zone is a `%`. The HTTP client reads
    /// no zone: none of its endpoints has one.
    Zoned(String),
    /// A name that holds a character past ASCII, as written.
    International(String),
}

/// What Python's URL class reads of a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Read<'t> {
    /// The scheme, in lower case; empty when the text names none.
    pub(super) scheme: String,
    /// What stands before the last `@` of the authority, as written.
    pub(super) user_information: &'t str,
    pub(super) host: Host,
    /// The host as written, in its brackets when it has them.
    pub(super) host_written: &'t str,
    /// The port, unless it is the scheme's own.
    pub(super) port: Option<u32>,
    /// What follows the authority, as written: the path, the query and the
    /// fragment.
    pub(super) path: &'t str,
}

/// The scheme `text` starts with, as written, and what follows its colon:
/// a letter, then letters, digits, `+`, `.` and `-`, up to a colon. A text
/// that starts with a colon has an empty scheme; any other has none, and is
/// read whole.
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

/// The host and the port of an authority, after its user information: a
/// host in brackets ends at the last bracket, any other at the first colon.
fn host_and_port(text: &str) -> (&str, &str) {
    let bracketed = text.starts_with('[').then(|| text.rsplit_once(']'));
    if let Some((_, after)) = bracketed.flatten() {
        let host = text.len().saturating_sub(after.len());
        let (host, after) = text.split_at_checked(host).unwrap_or((text, ""));
        return (host, after.strip_prefix(':').unwrap_or(after));
    }
    text.split_once(':').unwrap_or((text, ""))
}

/// Whether Python's `ipaddress.IPv6Address` reads `text`: an IPv6 address,
/// then maybe a zone after a `%`, which holds no other `%`.
pub(super) fn is_an_ipv6_address(text: &str) -> bool {
    let (address, zone) = match text.split_once('%') {
        Some((address, zone)) => (address, Some(zone)),
        None => (text, None),
    };
    let zone_reads = zone.is_none_or(|zone| !zone.is_empty() && !zone.contains('%'));
    zone_reads && address.parse::<Ipv6Addr>().is_ok()
}

/// What stands between the brackets of a host, as Python's `encode_host`
/// reads it: an IPv6 address, then maybe a zone after a `%`, which
/// RFC 6874 writes `%25`.
fn bracketed(inside: &str) -> Result<Host, Unread> {
    let Some((address, zone)) = inside.split_once('%') else {
        let address = inside.parse().map_err(|_| Unread::Invalid)?;
        return Ok(Host::V6(address, inside.len()));
    };
    // Python drops the `25` a zone starts with when it holds more.
    let zone = match zone.strip_prefix("25") {
        Some(rest) if zone.chars().count() > 2 => rest,
        _ => zone,
    };
    let zoned = format!("{address}%{zone}");
    if !is_an_ipv6_address(&zoned) {
        return Err(Unread::Invalid);
    }
    Ok(Host::Zoned(zoned))
}

/// Whether Python's IDNA codec refuses `name`, a name that holds a
/// character past ASCII: one of its ASCII characters is neither a letter,
/// a digit, a hyphen nor a dot. Any other it may read.
fn idna_refuses(name: &str) -> bool {
    let of_a_label = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.');
    name.chars().any(|c| c.is_ascii() && !of_a_label(c))
}

/// A host as Python's `encode_host` reads it: four numbers between dots
/// must be an IPv4 address, a host in brackets an IPv6 one, a name past
/// ASCII one its IDNA codec reads.
fn host_of(written: &str) -> Result<Host, Unread> {
    if written.is_empty() {
        return Ok(Host::Absent);
    }
    let numbers: Vec<&str> = written.split('.').collect();
    let number = |part: &&str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if numbers.len() == 4 && numbers.iter().all(number) {
        let address: Ipv4Addr = written.parse().map_err(|_| Unread::Invalid)?;
        return Ok(Host::Name(address.to_string()));
    }
    let inside = written.strip_prefix('[').and_then(|w| w.strip_suffix(']'));
    if let Some(inside) = inside {
        return bracketed(inside);
    }
    if written.is_ascii() {
        Ok(Host::Name(written.to_ascii_lowercase()))
    } else if idna_refuses(written) {
        Err(Unread::Invalid)
    } else {
        Ok(Host::International(written.to_owned()))
    }
}

/// Whether Python's `int` may read `text`: digits, of any script, parted
/// by single underscores, after a sign, between white space.
fn int_may_read(text: &str) -> bool {
    let text = text.trim_matches(char::is_whitespace);
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let digit = |c: char| c.is_ascii_digit() || !c.is_ascii();
    let group = |group: &str| !group.is_empty() && group.chars().all(digit);
    digits.split('_').all(group)
}

/// A port as Python's `normalize_port` reads it, under the scheme as it was
/// written: none when it is empty or that scheme's own. Python looks the
/// scheme up as written, so `HTTPS://host:443` keeps its port. A port
/// written otherwise than in digits, which Python's `int` may read, is not
/// read here.
fn port_of(written: &str, scheme: &str) -> Result<Option<u32>, Unread> {
    if written.is_empty() {
        return Ok(None);
    }
    if !written.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(if int_may_read(written) {
            Unread::Unbuilt
        } else {
            Unread::Invalid
        });
    }
    let digits = written.trim_start_matches('0');
    // A number no port reaches is kept as one no endpoint has.
    let port = match digits.len() {
        0 => 0,
        1..=9 => digits.parse().map_err(|_| Unread::Invalid)?,
        _ => u32::MAX,
    };
    let own = match scheme {
        "ftp" => Some(21),
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        _ => None,
    };
    Ok(Some(port).filter(|port| Some(*port) != own))
}

/// `text` as Python's URL class reads it.
///
/// # Errors
///
/// A text Python's URL class refuses: one that holds an ASCII control
/// character, an address that is none, a name its IDNA codec refuses, a
/// port that is no number, a path that cannot follow what stands before
/// it. And a port written otherwise than in digits, which this client does
/// not read.
pub(super) fn read(text: &str) -> Result<Read<'_>, Unread> {
    let printable = |c: char| !c.is_ascii() || (' '..='~').contains(&c);
    if text.chars().count() > LONGEST || !text.chars().all(printable) {
        return Err(Unread::Invalid);
    }
    let (scheme, rest) = scheme_of(text);
    let (authority, path) = match rest.strip_prefix("//") {
        Some(after) => {
            let end = after.find(['/', '?', '#']).unwrap_or(after.len());
            after.split_at_checked(end).unwrap_or((after, ""))
        }
        None => ("", rest),
    };
    let (user_information, after) = authority.rsplit_once('@').unwrap_or(("", authority));
    let (host_written, port) = host_and_port(after);
    let host = host_of(host_written)?;
    let port = port_of(port, scheme)?;
    let has_authority = !user_information.is_empty() || host != Host::Absent || port.is_some();
    // A text that names neither a scheme nor an authority is a relative
    // reference, whose path starts with neither `//` nor a colon.
    let relative = scheme.is_empty() && !has_authority;
    if relative && (path.starts_with("//") || path.starts_with(':')) {
        return Err(Unread::Invalid);
    }
    Ok(Read {
        scheme: scheme.to_ascii_lowercase(),
        user_information,
        host,
        host_written,
        port,
        path,
    })
}

/// The hosts a pattern applies to.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Hosts {
    /// Every host.
    Every,
    /// The host of that name, or of that IPv4 address.
    Named(String),
    /// The host of that IPv6 address.
    Address(Ipv6Addr),
    /// The hosts of that IPv6 address with a zone: none of the HTTP
    /// client's.
    Zoned,
    /// The hosts of the addresses of a range.
    Network(Network),
    /// The hosts under a name: `*.name`.
    Under(String),
    /// A name and the hosts under it: `*name`.
    AtOrUnder(String),
}

/// Where a pattern stands among the others, as Python sorts them: one with
/// a port first; then one with a host, then a range, then one with
/// neither; the smaller range (the fewer bits past its prefix); the longest
/// host; the longest scheme.
pub(super) type Rank = (bool, u8, u8, Reverse<usize>, Reverse<usize>);

/// The endpoints a rule applies to: Python's `URLPattern`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Pattern {
    /// The scheme, when the pattern names one other than `all`.
    scheme: Option<String>,
    hosts: Hosts,
    port: Option<u32>,
    pub(super) rank: Rank,
}

/// Whether `name` is under `domain`: something, a dot, then `domain`.
fn under(name: &str, domain: &str) -> bool {
    let before = name.strip_suffix(domain);
    let label = before.and_then(|before| before.strip_suffix('.'));
    label.is_some_and(|label| !label.is_empty())
}

/// Whether `url` is dialed at the IPv4 address the HTTP client reads
/// `written` as: an address written short (`127.1`) names the address it
/// stands for, which an endpoint written the same way is dialed at.
fn dials(written: &str, url: &reqwest::Url) -> bool {
    let named = url::Host::parse(written);
    matches!(
        (named, url.host()),
        (Ok(url::Host::Ipv4(named)), Some(url::Host::Ipv4(dialed))) if named == dialed
    )
}

impl Pattern {
    /// The pattern `written` is, a URL whose scheme may be `all` and whose
    /// host may start with a star, or be a range.
    ///
    /// # Errors
    ///
    /// [`Unread::Invalid`] for a text Python's URL class refuses (see
    /// [`read`]), a range that does not read among them.
    /// [`Unread::Unbuilt`] for a name in Punycode beside a star, which
    /// Python's client fails on when it is built; and for a name that holds
    /// a character past ASCII, which this client does not read.
    pub(super) fn of(written: &str) -> Result<Self, Unread> {
        let read = read(written)?;
        let (hosts, length) = match &read.host {
            Host::Absent => (Hosts::Every, 0),
            Host::V6(address, length) => (Hosts::Address(*address), *length),
            Host::Zoned(zoned) => (Hosts::Zoned, zoned.chars().count()),
            Host::International(_) => return Err(Unread::Unbuilt),
            Host::Name(name) => {
                if name.contains("xn--") && name.contains('*') {
                    return Err(Unread::Unbuilt);
                }
                let length = name.len();
                if name == "*" {
                    (Hosts::Every, 0)
                } else if let Some(domain) = name.strip_prefix("*.") {
                    (Hosts::Under(domain.to_owned()), length)
                } else if let Some(domain) = name.strip_prefix('*') {
                    (Hosts::AtOrUnder(domain.to_owned()), length)
                } else {
                    (Hosts::Named(name.clone()), length)
                }
            }
        };
        let (hosts, kind, past_the_prefix, length) = match network_of(written, &read)? {
            Some(network) => {
                let past = network.bits().saturating_sub(network.prefix);
                (Hosts::Network(network), 1, past, 0)
            }
            None if length > 0 => (hosts, 0, 0, length),
            None => (hosts, 2, 0, 0),
        };
        let scheme = Some(read.scheme).filter(|scheme| !scheme.is_empty() && scheme != "all");
        let scheme_length = scheme.as_ref().map_or(0, String::len);
        Ok(Self {
            scheme,
            hosts,
            port: read.port,
            rank: (
                read.port.is_none(),
                kind,
                past_the_prefix,
                Reverse(length),
                Reverse(scheme_length),
            ),
        })
    }

    /// Whether the pattern applies to `url`, an endpoint: its scheme, its
    /// host as the HTTP client reads it, and its port unless it is its
    /// scheme's own.
    pub(super) fn applies_to(&self, url: &reqwest::Url) -> bool {
        let scheme = |scheme: &String| scheme == url.scheme();
        let port = |port: u32| url.port().map(u32::from) == Some(port);
        self.scheme.as_ref().is_none_or(scheme)
            && self.port.is_none_or(port)
            && self.applies_to_host(url)
    }

    /// Whether the pattern applies to the host of `url`, as the HTTP client
    /// reads it: a name in lower case, or an address in the one form the
    /// client writes it in.
    fn applies_to_host(&self, url: &reqwest::Url) -> bool {
        let (name, address) = match url.host() {
            Some(url::Host::Domain(name)) => (name.to_owned(), None),
            Some(url::Host::Ipv4(address)) => (address.to_string(), None),
            Some(url::Host::Ipv6(address)) => (address.to_string(), Some(address)),
            None => (String::new(), None),
        };
        match &self.hosts {
            Hosts::Every => true,
            Hosts::Named(named) => *named == name || dials(named, url),
            Hosts::Address(named) => address == Some(*named),
            Hosts::Zoned => false,
            Hosts::Network(network) => match url.host() {
                Some(url::Host::Ipv4(dialed)) => network.holds(IpAddr::V4(dialed)),
                Some(url::Host::Ipv6(dialed)) => network.holds(IpAddr::V6(dialed)),
                _ => false,
            },
            Hosts::Under(domain) => under(&name, domain),
            Hosts::AtOrUnder(domain) => {
                name == *domain || under(&name, domain) || dials(domain, url)
            }
        }
    }
}
