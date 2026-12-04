//! A text of a proxy variable, read as httpx2 2.17's `URL` class reads it:
//! the URL of a proxy, and that of a pattern of `NO_PROXY`, quirks
//! included: a port is dropped as its scheme's own only under a scheme
//! written in lower case (`HTTPS://host:443` keeps it).

use std::net::{Ipv4Addr, Ipv6Addr};

use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

mod idna_codec;

pub use self::idna_codec::idna_encoded;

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

/// The signs httpx2's `encode_host` percent-encodes in an ASCII name that
/// reach a host, each as it writes it there. The others it encodes never
/// do: one ends the authority (`/`, `?`, `#`), parts it (`@`, `:`), or is
/// refused first (an ASCII control).
const PERCENT_ENCODED: [(char, &str); 6] = [
    (' ', "%20"),
    ('<', "%3C"),
    ('>', "%3E"),
    ('[', "%5B"),
    (']', "%5D"),
    ('^', "%5E"),
];

/// `name` as httpx2's `encode_host` holds an ASCII name: a sign it
/// percent-encodes is three characters (`%20`).
fn percent_encoded(name: &str) -> String {
    let mut encoded = String::with_capacity(name.len());
    for c in name.chars() {
        match PERCENT_ENCODED.iter().find(|(sign, _)| *sign == c) {
            Some((_, written)) => encoded.push_str(written),
            None => encoded.push(c),
        }
    }
    encoded
}

impl Host {
    /// Whether Python's IDNA codec refuses to read the host back, as
    /// httpx2's `URL.host` reads a host that holds `xn--`: the host of a
    /// pattern is read so, and Python's client fails on it when it is
    /// built. It reads a name as `encode_host` holds it, percent-encoded,
    /// and a zone as written.
    pub(super) fn undecoded(&self) -> bool {
        match self {
            Host::Name(written) => {
                written.contains("xn--") && idna_codec::decode_refuses(&percent_encoded(written))
            }
            Host::Zoned(written) => written.contains("xn--") && idna_codec::decode_refuses(written),
            Host::Absent | Host::V6(..) | Host::International(_) => false,
        }
    }
}

/// A port as Python's `normalize_port` reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Port {
    /// None is written, or the scheme's own.
    Absent,
    /// That number.
    Number(u32),
    /// A number Python's `int` reads, in the digits of its Unicode database,
    /// written otherwise than in ASCII digits alone (`+3128`, `٣١٢٨`), which
    /// this client does not read.
    Otherwise,
}

impl Port {
    /// The number of the port, none for the scheme's own.
    ///
    /// # Errors
    ///
    /// [`Unread::Unbuilt`] for a port written otherwise than in ASCII
    /// digits, which Python's client reads and this one does not.
    pub(super) fn number(self) -> Result<Option<u32>, Unread> {
        match self {
            Port::Absent => Ok(None),
            Port::Number(number) => Ok(Some(number)),
            Port::Otherwise => Err(Unread::Unbuilt),
        }
    }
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
    /// The port, as Python reads it under the scheme as written.
    pub(super) port: Port,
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
    } else if idna_encoded(written).is_none() {
        Err(Unread::Invalid)
    } else {
        Ok(Host::International(written.to_owned()))
    }
}

/// The most digits Python's `int` reads, zeros before the number counted:
/// the interpreter's limit on a text it converts
/// (`sys.get_int_max_str_digits()`).
const MOST_DIGITS: usize = 4_300;

/// The decimal digits Unicode added after the database of Python 3.13
/// (15.1), which its `int` does not read: those of Garay, Pa-O, Eastern Pwo
/// Karen, Sunuwar, Tolong Siki, Gurung Khema, Kirat Rai and Ol Onal, and the
/// outlined digits.
const DIGITS_AFTER_PYTHON: [(char, char); 8] = [
    ('\u{10d40}', '\u{10d49}'),
    ('\u{116d0}', '\u{116e3}'),
    ('\u{11bf0}', '\u{11bf9}'),
    ('\u{11de0}', '\u{11de9}'),
    ('\u{16130}', '\u{16139}'),
    ('\u{16d70}', '\u{16d79}'),
    ('\u{1ccf0}', '\u{1ccf9}'),
    ('\u{1e5f1}', '\u{1e5fa}'),
];

/// Whether Python's `int` reads `c` as a decimal digit: one of the general
/// category `Nd` in Python's Unicode database.
fn decimal(c: char) -> bool {
    let after_python = |&(low, high): &(char, char)| (low..=high).contains(&c);
    c.general_category() == GeneralCategory::DecimalNumber
        && !DIGITS_AFTER_PYTHON.iter().any(after_python)
}

/// What Python's `int` reads of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Int {
    /// ASCII digits alone.
    Digits,
    /// A number written otherwise: white space at its ends, a sign, single
    /// underscores between digits, digits of another script (`٨٤٤٣`).
    Otherwise,
    /// No number: Python's `int` raises.
    NoNumber,
}

/// What Python's `int` reads of `text`: at most 4,300 decimal digits of any
/// script its Unicode database holds, parted by single underscores, after a
/// sign, between white space.
///
/// The white space `int` takes is Rust's: four ASCII controls (`\x1c` to
/// `\x1f`) are white space to Python's `str.strip`, not to `int`.
pub(super) fn int_of(text: &str) -> Int {
    let trimmed = text.trim_matches(char::is_whitespace);
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let group = |group: &str| !group.is_empty() && group.chars().all(decimal);
    let counted = digits.chars().filter(|c| *c != '_').count();
    if !digits.split('_').all(group) || counted > MOST_DIGITS {
        Int::NoNumber
    } else if text.bytes().all(|byte| byte.is_ascii_digit()) {
        Int::Digits
    } else {
        Int::Otherwise
    }
}

/// A port as Python's `normalize_port` reads it, under the scheme as it was
/// written: none when it is empty or that scheme's own. Python looks the
/// scheme up as written, so `HTTPS://host:443` keeps its port.
fn port_of(written: &str, scheme: &str) -> Result<Port, Unread> {
    if written.is_empty() {
        return Ok(Port::Absent);
    }
    match int_of(written) {
        Int::Digits => {}
        Int::Otherwise => return Ok(Port::Otherwise),
        Int::NoNumber => return Err(Unread::Invalid),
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
    Ok(if Some(port) == own {
        Port::Absent
    } else {
        Port::Number(port)
    })
}

/// `text` as Python's URL class reads it.
///
/// # Errors
///
/// A text Python's URL class refuses: one that holds an ASCII control
/// character, an address that is none, a name its IDNA codec refuses, a
/// port that is no number, a path that cannot follow what stands before
/// it.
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
    let named = host != Host::Absent || port != Port::Absent;
    let has_authority = !user_information.is_empty() || named;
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
