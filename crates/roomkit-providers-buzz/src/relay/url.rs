//! The part of Python's `urllib.parse` that websockets reads a relay's URL,
//! a redirect's `Location` and a proxy with: `urlsplit` and what it gives of
//! a network location (`hostname`, `port`, `username`, `password`),
//! `urljoin`, and `unquote`. Each is written as Python 3.12 writes it, so
//! that a URL is read, and a failure worded, as websockets reads and words
//! it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use roomkit_core::rules::python_repr;
use unicode_normalization::UnicodeNormalization as _;

pub(crate) use self::iri::{idna, quoted};
pub(crate) use self::join::joined;

mod iri;
mod join;

/// A URL split as `urlsplit` splits it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Split {
    /// The scheme, in lower case: empty where the URL names none.
    pub(crate) scheme: String,
    /// The network location: user information, host and port.
    pub(crate) netloc: String,
    pub(crate) path: String,
    pub(crate) query: String,
    pub(crate) fragment: String,
}

/// Whether `sign` may stand in a scheme: Python's `scheme_chars`.
fn of_a_scheme(sign: char) -> bool {
    sign.is_ascii_alphanumeric() || matches!(sign, '+' | '-' | '.')
}

impl Split {
    /// `url` as `urlsplit(url, scheme)` splits it, `scheme` standing where
    /// the URL names none.
    ///
    /// # Errors
    ///
    /// Python's words of a network location whose brackets do not hold an
    /// IPv6 or `IPvFuture` address, or that NFKC gives a delimiter it did not
    /// hold.
    pub(crate) fn of(url: &str, scheme: &str) -> Result<Self, String> {
        let removed = |sign: &char| !matches!(sign, '\t' | '\r' | '\n');
        let url: String = url
            .trim_start_matches(|sign: char| sign <= ' ')
            .chars()
            .filter(removed)
            .collect();
        let mut split = Self {
            scheme: scheme
                .trim_matches(|sign: char| sign <= ' ')
                .chars()
                .filter(removed)
                .collect(),
            ..Self::default()
        };
        let mut rest = url.as_str();
        if let Some((named, after)) = rest.split_once(':')
            && named.starts_with(|sign: char| sign.is_ascii_alphabetic())
            && named.chars().all(of_a_scheme)
        {
            split.scheme = named.to_ascii_lowercase();
            rest = after;
        }
        if let Some(after) = rest.strip_prefix("//") {
            let end = after.find(['/', '?', '#']).unwrap_or(after.len());
            let (netloc, after) = after.split_at(end);
            netloc.clone_into(&mut split.netloc);
            rest = after;
            checked_brackets(&split.netloc)?;
        }
        if let Some((before, fragment)) = rest.split_once('#') {
            fragment.clone_into(&mut split.fragment);
            rest = before;
        }
        if let Some((before, query)) = rest.split_once('?') {
            query.clone_into(&mut split.query);
            rest = before;
        }
        rest.clone_into(&mut split.path);
        checked_under_nfkc(&split.netloc)?;
        Ok(split)
    }

    /// The host and the port the network location writes, as Python's
    /// `_hostinfo` reads them: after the last `@`, the host within
    /// brackets where it opens one.
    fn host_and_port(&self) -> (&str, &str) {
        let info = self
            .netloc
            .rsplit_once('@')
            .map_or(self.netloc.as_str(), |(_, after)| after);
        match info.split_once('[') {
            Some((_, bracketed)) => {
                let (host, after) = bracketed.split_once(']').unwrap_or((bracketed, ""));
                (host, after.split_once(':').map_or("", |(_, port)| port))
            }
            None => info.split_once(':').unwrap_or((info, "")),
        }
    }

    /// The host, in lower case but for an IPv6 address's zone: `None`
    /// where the URL names none.
    pub(crate) fn hostname(&self) -> Option<String> {
        let (host, _) = self.host_and_port();
        if host.is_empty() {
            return None;
        }
        let (address, zone) = host
            .split_once('%')
            .map_or((host, None), |(a, z)| (a, Some(z)));
        let mut hostname = address.to_lowercase();
        if let Some(zone) = zone {
            hostname.push('%');
            hostname.push_str(zone);
        }
        Some(hostname)
    }

    /// The port: `None` where the URL names none.
    ///
    /// # Errors
    ///
    /// Python's words of a port that is no number, or is past the last.
    pub(crate) fn port(&self) -> Result<Option<u16>, String> {
        let (_, port) = self.host_and_port();
        if port.is_empty() {
            return Ok(None);
        }
        if !port.chars().all(|sign| sign.is_ascii_digit()) {
            let written = python_repr(port);
            return Err(format!(
                "Port could not be cast to integer value as {written}"
            ));
        }
        let digits = port.trim_start_matches('0');
        let number = if digits.is_empty() {
            Ok(0)
        } else {
            digits.parse::<u16>()
        };
        number
            .map(Some)
            .map_err(|_| "Port out of range 0-65535".to_owned())
    }

    /// The user information: the user, and the password where a colon
    /// follows it; `None` where the URL writes none.
    pub(crate) fn user_information(&self) -> Option<(&str, Option<&str>)> {
        let (information, _) = self.netloc.rsplit_once('@')?;
        Some(match information.split_once(':') {
            Some((user, password)) => (user, Some(password)),
            None => (information, None),
        })
    }

    /// The URL these parts write: Python's `urlunsplit`.
    pub(crate) fn written(&self) -> String {
        let mut url = self.path.clone();
        if !self.netloc.is_empty() {
            if !url.is_empty() && !url.starts_with('/') {
                url.insert(0, '/');
            }
            url = format!("//{}{url}", self.netloc);
        } else if url.starts_with("//")
            || (uses_a_network_location(&self.scheme) && (url.is_empty() || url.starts_with('/')))
        {
            url = format!("//{url}");
        }
        if !self.scheme.is_empty() {
            url = format!("{}:{url}", self.scheme);
        }
        if !self.query.is_empty() {
            url = format!("{url}?{}", self.query);
        }
        if !self.fragment.is_empty() {
            url = format!("{url}#{}", self.fragment);
        }
        url
    }
}

/// Whether a URL of `scheme` holds a network location: Python's
/// `uses_netloc`.
fn uses_a_network_location(scheme: &str) -> bool {
    const SCHEMES: [&str; 27] = [
        "",
        "ftp",
        "http",
        "gopher",
        "nntp",
        "telnet",
        "imap",
        "wais",
        "file",
        "mms",
        "https",
        "shttp",
        "snews",
        "prospero",
        "rtsp",
        "rtsps",
        "rtspu",
        "rsync",
        "svn",
        "svn+ssh",
        "sftp",
        "nfs",
        "git",
        "git+ssh",
        "ws",
        "wss",
        "itms-services",
    ];
    SCHEMES.contains(&scheme)
}

/// Refuses a network location that holds brackets, in Python's words, as
/// Python's `_check_bracketed_netloc` does: data before the `[` or between
/// the `]` and the port, then a host that is no IPv6 or `IPvFuture` address
/// ([`checked_bracketed_host`]). That host is the one in brackets or, where
/// the brackets stand only in the user information (`[user]:p@host`), the
/// host after the last `@`, which Python checks all the same.
fn checked_brackets(netloc: &str) -> Result<(), String> {
    const INVALID: &str = "Invalid IPv6 URL";
    let opens = netloc.contains('[');
    if opens != netloc.contains(']') {
        return Err(INVALID.to_owned());
    }
    if !opens {
        return Ok(());
    }
    let host_and_port = netloc.rsplit_once('@').map_or(netloc, |(_, after)| after);
    let host = match host_and_port.split_once('[') {
        Some((before, bracketed)) => {
            let (host, after) = bracketed.split_once(']').unwrap_or((bracketed, ""));
            if !before.is_empty() || !(after.is_empty() || after.starts_with(':')) {
                return Err(INVALID.to_owned());
            }
            host
        }
        None => host_and_port
            .split_once(':')
            .map_or(host_and_port, |(host, _)| host),
    };
    checked_bracketed_host(host)
}

/// Refuses a host in brackets as Python's `_check_bracketed_host` does: an
/// `IPvFuture` address (`v`, hexadecimal digits, a dot, then anything but a
/// line feed), or an IPv6 address as `ipaddress.ip_address` reads one, its
/// zone neither empty nor holding a `%`.
fn checked_bracketed_host(host: &str) -> Result<(), String> {
    if let Some(future) = host.strip_prefix('v') {
        let after_digits = future.trim_start_matches(|sign: char| sign.is_ascii_hexdigit());
        let valid = after_digits.len() < future.len()
            && after_digits
                .strip_prefix('.')
                .is_some_and(|rest| !rest.is_empty() && !rest.contains('\n'));
        return if valid {
            Ok(())
        } else {
            Err("IPvFuture address is invalid".to_owned())
        };
    }
    match ip_address(host) {
        Some(IpAddr::V6(_)) => Ok(()),
        Some(IpAddr::V4(_)) => Err("An IPv4 address cannot be in brackets".to_owned()),
        None => Err(format!(
            "{} does not appear to be an IPv4 or IPv6 address",
            python_repr(host)
        )),
    }
}

/// `text` as Python's `ipaddress.ip_address` reads it: an IPv4 address, or
/// an IPv6 address and its zone after a `%`, which is not empty and holds no
/// other `%`. `None` where it reads neither. Python also refuses a `/`
/// anywhere in it; none reaches here, since a netloc ends at the first `/`.
fn ip_address(text: &str) -> Option<IpAddr> {
    if let Ok(address) = text.parse::<Ipv4Addr>() {
        return Some(IpAddr::V4(address));
    }
    let (address, zone) = text
        .split_once('%')
        .map_or((text, None), |(address, zone)| (address, Some(zone)));
    if zone.is_some_and(|zone| zone.is_empty() || zone.contains('%')) {
        return None;
    }
    address.parse::<Ipv6Addr>().ok().map(IpAddr::V6)
}

/// A network location as Python's `_checknetloc` checks it: one that is no
/// ASCII is refused where NFKC turns one of its signs into a delimiter
/// (`/`, `?`, `#`, `@`, `:`), the delimiters it already holds set aside: a
/// fullwidth `＠` in a password, which would end the user information.
///
/// # Errors
///
/// Python's words, which name the whole network location.
fn checked_under_nfkc(netloc: &str) -> Result<(), String> {
    if netloc.is_ascii() {
        return Ok(());
    }
    let held: String = netloc
        .chars()
        .filter(|sign| !"@:#?".contains(*sign))
        .collect();
    let normalized: String = held.nfkc().collect();
    if normalized == held || !normalized.contains(['/', '?', '#', '@', ':']) {
        return Ok(());
    }
    Err(format!(
        "netloc '{netloc}' contains invalid characters under NFKC normalization"
    ))
}

/// `text` with each `%` and two hexadecimal digits written as the byte
/// they stand for, as Python's `unquote(text, errors="strict")` reads it:
/// each run of ASCII decoded on its own, the rest kept as it is.
///
/// # Errors
///
/// Python's words of the bytes of a run that are no UTF-8, their position
/// counted within the run.
pub(crate) fn unquoted(text: &str) -> Result<String, String> {
    let mut written = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let ascii = first.is_ascii();
        let end = rest
            .find(|c: char| c.is_ascii() != ascii)
            .unwrap_or(rest.len());
        let (run, after) = rest.split_at_checked(end).unwrap_or((rest, ""));
        if ascii {
            written.push_str(&run_unquoted(run)?);
        } else {
            written.push_str(run);
        }
        rest = after;
    }
    Ok(written)
}

/// A run of ASCII with its escapes decoded: Python's `unquote_to_bytes`,
/// then UTF-8, strictly.
fn run_unquoted(run: &str) -> Result<String, String> {
    let mut bytes = Vec::with_capacity(run.len());
    let mut rest = run.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        let escaped = after.split_at_checked(2).filter(|_| *first == b'%');
        if let Some(([high, low], past)) = escaped
            && let (Some(high), Some(low)) = (hex_digit(*high), hex_digit(*low))
        {
            bytes.push(high << 4 | low);
            rest = past;
        } else {
            bytes.push(*first);
            rest = after;
        }
    }
    String::from_utf8(bytes).map_err(|error| undecoded(&error))
}

/// The value of a hexadecimal digit: Python's `_hextobyte` reads no other
/// sign, a sign `+` among them.
fn hex_digit(sign: u8) -> Option<u8> {
    char::from(sign)
        .to_digit(16)
        .and_then(|digit| u8::try_from(digit).ok())
}

/// Python's words of bytes its UTF-8 codec does not decode: the byte, or
/// the range of bytes, that fails, and why.
fn undecoded(error: &std::string::FromUtf8Error) -> String {
    let at = error.utf8_error().valid_up_to();
    let bytes = error.as_bytes();
    let byte = bytes.get(at).copied().unwrap_or_default();
    let (end, reason) = match error.utf8_error().error_len() {
        None => (bytes.len(), "unexpected end of data"),
        Some(_) if (0x80..0xc2).contains(&byte) || byte > 0xf4 => (at + 1, "invalid start byte"),
        Some(length) => (at + length, "invalid continuation byte"),
    };
    if end > at + 1 {
        let last = end - 1;
        format!("'utf-8' codec can't decode bytes in position {at}-{last}: {reason}")
    } else {
        format!("'utf-8' codec can't decode byte {byte:#04x} in position {at}: {reason}")
    }
}

#[cfg(test)]
mod tests {
    use super::{Split, unquoted};

    // Python's `_checknetloc`, probed on Python 3.12: a network location
    // that NFKC gives a delimiter it did not hold is refused.
    #[test]
    fn a_network_location_is_checked_under_nfkc() {
        let words = |netloc: &str| {
            format!("netloc '{netloc}' contains invalid characters under NFKC normalization")
        };
        for refused in [
            "user:p\u{ff20}ss@relay.local",
            "a\u{2100}b@h",
            "h\u{ff1a}1",
            "u\u{ff03}@h",
            "u\u{ff1f}@h",
        ] {
            let url = format!("wss://{refused}");
            assert_eq!(Split::of(&url, ""), Err(words(refused)), "{url}");
        }
        assert_eq!(Split::of("//x\u{ff20}y", ""), Err(words("x\u{ff20}y")));
        for read in [
            "wss://relay.local",
            "wss://b\u{fc}cher.example",
            "wss://\u{ff11}\u{ff12}\u{ff17}.\u{ff10}.\u{ff10}.\u{ff11}",
            "wss://h/\u{ff20}",
            "wss://\u{fc}@h:1",
        ] {
            assert!(Split::of(read, "").is_ok(), "{read}");
        }
    }

    // Python's `_check_bracketed_netloc` and `_check_bracketed_host`, probed
    // on Python 3.12.12: the words `urlsplit` refuses a host in brackets
    // with, `None` where it reads it.
    #[test]
    fn a_host_in_brackets_is_checked_as_python_checks_it() {
        for (url, words) in [
            // IPvFuture: `v`, hexadecimal digits, a dot, then more.
            ("http://[v:s3cret]", Some("IPvFuture address is invalid")),
            ("http://[vx]/x", Some("IPvFuture address is invalid")),
            ("http://[v1.]/x", Some("IPvFuture address is invalid")),
            ("http://[v.x]/x", Some("IPvFuture address is invalid")),
            ("ws://[vx]:7777", Some("IPvFuture address is invalid")),
            ("ws://[vg.x]/", Some("IPvFuture address is invalid")),
            (
                "ws://[V1.x]/",
                Some("'V1.x' does not appear to be an IPv4 or IPv6 address"),
            ),
            ("ws://[v1.x]:7777/relay", None),
            ("ws://[vF.a:b]/", None),
            // A zone, neither empty nor holding a `%`, after an IPv6 address only.
            (
                "http://[::1%]/x",
                Some("'::1%' does not appear to be an IPv4 or IPv6 address"),
            ),
            (
                "http://[fe80::1%]:8080",
                Some("'fe80::1%' does not appear to be an IPv4 or IPv6 address"),
            ),
            (
                "http://[::1%a%b]/x",
                Some("'::1%a%b' does not appear to be an IPv4 or IPv6 address"),
            ),
            (
                "ws://[1.2.3.4%x]/",
                Some("'1.2.3.4%x' does not appear to be an IPv4 or IPv6 address"),
            ),
            ("ws://[fe80::1%eth0]:7777/", None),
            ("ws://[::ffff:1.2.3.4%x]/", None),
            // Brackets in the user information only: the host is checked all the same.
            (
                "ws://[user]:placeholder@relay.example/",
                Some("'relay.example' does not appear to be an IPv4 or IPv6 address"),
            ),
            (
                "ws://[a]@1.2.3.4/",
                Some("An IPv4 address cannot be in brackets"),
            ),
            (
                "ws://[a]@:80/",
                Some("'' does not appear to be an IPv4 or IPv6 address"),
            ),
            (
                "ws://a]@[b/",
                Some("'b' does not appear to be an IPv4 or IPv6 address"),
            ),
            ("ws://[a]@v1.x/", None),
            ("ws://[a]@[::1]/", None),
            // An address as `ipaddress` reads one.
            (
                "ws://[1.2.3.4]/",
                Some("An IPv4 address cannot be in brackets"),
            ),
            (
                "ws://[01.2.3.4]/",
                Some("'01.2.3.4' does not appear to be an IPv4 or IPv6 address"),
            ),
            (
                "ws://[::01.2.3.4]/",
                Some("'::01.2.3.4' does not appear to be an IPv4 or IPv6 address"),
            ),
            (
                "ws://[]/",
                Some("'' does not appear to be an IPv4 or IPv6 address"),
            ),
            (
                "ws://[1::2::3]/",
                Some("'1::2::3' does not appear to be an IPv4 or IPv6 address"),
            ),
            (
                "ws://[::1.2.3]/",
                Some("'::1.2.3' does not appear to be an IPv4 or IPv6 address"),
            ),
            ("ws://[::1]/", None),
            ("ws://[1:2:3:4:5:6:7::]/", None),
        ] {
            let split = Split::of(url, "").map(|_| ());
            assert_eq!(
                split,
                words.map_or(Ok(()), |words| Err(words.to_owned())),
                "{url}"
            );
        }
    }

    #[test]
    fn a_proxy_is_split_as_python_splits_it() {
        let split = Split::of("http://User:p%40ss@Proxy.Example:0080/", "").unwrap();
        assert_eq!(split.hostname().as_deref(), Some("proxy.example"));
        assert_eq!(split.port(), Ok(Some(80)));
        assert_eq!(split.user_information(), Some(("User", Some("p%40ss"))));
        assert_eq!(Split::of("127.0.0.1:3128", "").unwrap().scheme, "");
        assert_eq!(Split::of("localhost:3128", "").unwrap().scheme, "localhost");
        let port = |url: &str| Split::of(url, "").unwrap().port();
        assert_eq!(
            port("http://h:abc"),
            Err("Port could not be cast to integer value as 'abc'".to_owned())
        );
        assert_eq!(
            port("http://h:99999"),
            Err("Port out of range 0-65535".to_owned())
        );
        assert_eq!(
            Split::of("http://[::1", "").unwrap_err(),
            "Invalid IPv6 URL"
        );
    }

    #[test]
    fn credentials_are_unquoted_strictly() {
        assert_eq!(unquoted("p%40ss%zz").unwrap(), "p@ss%zz");
        assert_eq!(unquoted("a%+1%2").unwrap(), "a%+1%2");
        assert_eq!(
            unquoted("us%FFer").unwrap_err(),
            "'utf-8' codec can't decode byte 0xff in position 2: invalid start byte"
        );
    }
}
