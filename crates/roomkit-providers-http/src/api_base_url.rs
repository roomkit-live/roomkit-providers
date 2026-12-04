//! The base URL of a vendor's API a provider sends its credentials to:
//! Python's `validate_api_base_url`.
//!
//! A sandbox, a self-hosted server or a local fake under test may replace
//! the vendor's host, and the provider's credentials go with every request:
//! the URL must be HTTPS, or plain HTTP to this machine only, and carry no
//! credentials of its own. The URL is read as Python's `urllib.parse`
//! reads it (`CPython` 3.13), and no name is resolved: a host is this
//! machine when it is one of three names, or an address that reads as a
//! loopback one.

mod loopback;
#[cfg(test)]
mod python_api_base_urls;

use crate::public_url::{DELIMITER_LOOKALIKES, NFKC_REFUSED};

/// What the refusal of a URL with no scheme or no host says.
const NO_SCHEME_OR_HOST: &str = "API base URL must have a scheme and host";

/// What the refusal of a URL with user information says.
const CREDENTIALS: &str = "API base URL must not carry credentials";

/// What `urlsplit` says of a bracket misplaced.
const STRAY_BRACKET: &str = "Invalid IPv6 URL";

/// What `urlsplit` says of a host in brackets in which no address reads,
/// the host masked as RoomKit's Python masks it (RMK-2484): credentials in
/// brackets, or a password's tail after an unencoded `@` and `[`, read as
/// that host.
const NOT_AN_ADDRESS: &str = "'***' does not appear to be an IPv4 or IPv6 address";

/// Checks the base URL of a vendor's API, and returns it without its
/// trailing slashes: Python's `validate_api_base_url`.
///
/// # Errors
///
/// Python's words, those of its `ValueError`: for a URL with no scheme or
/// no host, one that carries user information, one over plain HTTP to
/// another machine or over another scheme, and those of `urlsplit` for a
/// URL it cannot split, the piece of the URL those repeat masked as
/// RoomKit's Python masks it: nothing of a password in them.
#[doc(hidden)]
pub fn validate_api_base_url(url: &str) -> Result<&str, String> {
    let split = Split::of(url)?;
    let hostname = split.hostname().filter(|_| !split.scheme.is_empty());
    let Some(hostname) = hostname else {
        return Err(NO_SCHEME_OR_HOST.to_owned());
    };
    if split.carries_credentials() {
        return Err(CREDENTIALS.to_owned());
    }
    let taken = url.trim_end_matches('/');
    if split.scheme == "https" {
        return Ok(taken);
    }
    if split.scheme == "http" && loopback::is_loopback_host(&hostname)? {
        return Ok(taken);
    }
    Err(format!(
        "API base URL must use https (plain http only to this machine), got {}://{hostname}",
        split.scheme
    ))
}

/// A URL's scheme and network location, as Python's `urlsplit` reads them.
struct Split {
    /// The scheme in lower case, empty when the URL names none.
    scheme: String,
    /// What follows `//`, up to the first `/`, `?` or `#`.
    netloc: String,
}

impl Split {
    /// Splits `url` as `urlsplit` does: leading spaces and controls
    /// dropped, tabs and line breaks removed wherever they stand.
    fn of(url: &str) -> Result<Self, String> {
        let url = url.trim_start_matches(|character: char| character <= ' ');
        let url: String = url
            .chars()
            .filter(|character| !matches!(character, '\t' | '\r' | '\n'))
            .collect();
        let (scheme, rest) = scheme_of(&url);
        let netloc = rest.strip_prefix("//").map_or("", |after| {
            after.split(['/', '?', '#']).next().unwrap_or_default()
        });
        let (opens, closes) = (netloc.contains('['), netloc.contains(']'));
        if opens != closes {
            return Err(STRAY_BRACKET.to_owned());
        }
        if opens {
            check_bracketed_netloc(netloc)?;
        }
        check_netloc(netloc)?;
        Ok(Self {
            scheme,
            netloc: netloc.to_owned(),
        })
    }

    /// The host: what follows the last `@`, inside brackets or before the
    /// port's `:`, in lower case but for an IPv6 zone; `None` when empty.
    fn hostname(&self) -> Option<String> {
        let (_, hostinfo) = self.netloc.rsplit_once('@').unwrap_or(("", &self.netloc));
        let hostname = match hostinfo.split_once('[') {
            Some((_, bracketed)) => bracketed
                .split_once(']')
                .map_or(bracketed, |(host, _)| host),
            None => hostinfo.split_once(':').map_or(hostinfo, |(host, _)| host),
        };
        if hostname.is_empty() {
            return None;
        }
        let (address, zone) = match hostname.split_once('%') {
            Some((address, zone)) => (address, Some(zone)),
            None => (hostname, None),
        };
        let lowered = address.to_lowercase();
        Some(match zone {
            Some(zone) => format!("{lowered}%{zone}"),
            None => lowered,
        })
    }

    /// Whether the user information names a user or a password that is no
    /// empty text: Python's `parsed.username or parsed.password`.
    fn carries_credentials(&self) -> bool {
        let Some((userinfo, _)) = self.netloc.rsplit_once('@') else {
            return false;
        };
        let (username, password) = userinfo.split_once(':').unwrap_or((userinfo, ""));
        !username.is_empty() || !password.is_empty()
    }
}

/// The scheme of `url`, in lower case, and what follows its `:`; no scheme
/// and the whole URL when what stands before the first `:` is none.
fn scheme_of(url: &str) -> (String, &str) {
    let Some((written, rest)) = url
        .split_once(':')
        .filter(|(written, _)| !written.is_empty())
    else {
        return (String::new(), url);
    };
    let starts_with_letter = written.starts_with(|first: char| first.is_ascii_alphabetic());
    let is_scheme = written
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.'));
    if starts_with_letter && is_scheme {
        (written.to_ascii_lowercase(), rest)
    } else {
        (String::new(), url)
    }
}

/// `urlsplit`'s check of a network location with brackets: nothing before
/// the bracket, nothing but a port after it, and inside it an IPv6 address
/// or a future one.
fn check_bracketed_netloc(netloc: &str) -> Result<(), String> {
    let (_, host_port) = netloc.rsplit_once('@').unwrap_or(("", netloc));
    let hostname = match host_port.split_once('[') {
        Some((before, bracketed)) => {
            if !before.is_empty() {
                return Err(STRAY_BRACKET.to_owned());
            }
            let (hostname, port) = bracketed.split_once(']').unwrap_or((bracketed, ""));
            if !port.is_empty() && !port.starts_with(':') {
                return Err(STRAY_BRACKET.to_owned());
            }
            hostname
        }
        None => host_port
            .split_once(':')
            .map_or(host_port, |(host, _)| host),
    };
    check_bracketed_host(hostname)
}

/// `urlsplit`'s check of a host between brackets.
fn check_bracketed_host(hostname: &str) -> Result<(), String> {
    if let Some(future) = hostname.strip_prefix('v') {
        // `\Av[a-fA-F0-9]+\..+\Z`.
        let valid = future.split_once('.').is_some_and(|(version, address)| {
            !version.is_empty()
                && version.bytes().all(|byte| byte.is_ascii_hexdigit())
                && !address.is_empty()
        });
        return if valid {
            Ok(())
        } else {
            Err("IPvFuture address is invalid".to_owned())
        };
    }
    if loopback::strict_ipv4(hostname).is_some() {
        return Err("An IPv4 address cannot be in brackets".to_owned());
    }
    if loopback::scoped_ipv6(hostname).is_none() {
        return Err(NOT_AN_ADDRESS.to_owned());
    }
    Ok(())
}

/// `urlsplit`'s check of a network location past ASCII: none of its
/// characters may normalize (NFKC) to a delimiter. The refusal masks the
/// network location, as RoomKit's Python does (RMK-2391).
fn check_netloc(netloc: &str) -> Result<(), String> {
    if netloc.is_ascii() || !netloc.contains(DELIMITER_LOOKALIKES) {
        return Ok(());
    }
    Err(NFKC_REFUSED.to_owned())
}
