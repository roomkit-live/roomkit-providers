//! The relay's WebSocket URI as websockets' `parse_uri` reads it, and the
//! redirect websockets follows from it.
//!
//! Its user information, each part unquoted strictly, is what the upgrade's
//! `Authorization` sends; the words of a URI refused leave it out. A URI that is no ASCII is an IRI, written as a
//! URI as websockets writes it: its host in IDNA, its path and its query
//! quoted, the delimiters of RFC 3987 kept.

use std::net::Ipv6Addr;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::url::{Split, idna, joined, quoted, unquoted};
use crate::user_information::without_unread_user_information;

/// What a quoted path or query keeps as it is: websockets' `DELIMS`.
const DELIMS: &str = ":/?#[]@!$&'()*+,;=";

/// What the source says where websockets asserts that a relay URL's user
/// holds no colon: Python's assertion has no words, its class stands for
/// them.
const USER_WITH_A_COLON: &str = "AssertionError";

/// The statuses of a redirect websockets follows, where the answer names a
/// `Location`.
pub(crate) const REDIRECTS: [u16; 6] = [300, 301, 302, 303, 307, 308];

/// A WebSocket URI: websockets' `WebSocketURI`.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Target {
    /// Whether the scheme is `wss`.
    pub(crate) secure: bool,
    /// The host, in lower case.
    pub(crate) host: String,
    /// The port, the scheme's where the URI names none.
    pub(crate) port: u16,
    /// The path and the query the upgrade asks for: `/` where the URI
    /// names no path.
    pub(crate) resource: String,
    /// The user and the password the user information names, unquoted.
    pub(crate) user_info: Option<(String, String)>,
}

/// Its user is shown, its password never.
impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let user = self.user_info.as_ref().map(|(user, _)| user);
        f.debug_struct("Target")
            .field("secure", &self.secure)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("resource", &self.resource)
            .field("user", &user)
            .finish_non_exhaustive()
    }
}

impl Target {
    /// `uri` as websockets' `parse_uri` reads it.
    ///
    /// # Errors
    ///
    /// websockets' words of a URI it refuses (`<uri> isn't a valid URI:
    /// scheme isn't ws or wss`), the URI without a password
    /// (`without_unread_user_information`);
    /// Python's of one `urlsplit` refuses, or of user information that
    /// does not decode.
    pub(crate) fn read(uri: &str) -> Result<Self, String> {
        let shown = without_unread_user_information(uri);
        let invalid = |reason: &str| format!("{shown} isn't a valid URI: {reason}");
        let split = Split::of(uri, "")?;
        let secure = match split.scheme.as_str() {
            "wss" => true,
            "ws" => false,
            _ => return Err(invalid("scheme isn't ws or wss")),
        };
        let Some(host) = split.hostname() else {
            return Err(invalid("hostname isn't provided"));
        };
        if !split.fragment.is_empty() {
            return Err(invalid("fragment identifier is meaningless"));
        }
        let default = if secure { 443 } else { 80 };
        let port = split.port()?.filter(|port| *port != 0).unwrap_or(default);
        let user_info = match split.user_information() {
            None => None,
            Some((_, None)) => return Err(invalid("username provided without password")),
            Some((user, Some(password))) => Some((unquoted(user)?, unquoted(password)?)),
        };
        let (host, path, query) = if uri.is_ascii() {
            (host, split.path.clone(), split.query.clone())
        } else {
            (
                idna(&host)?,
                quoted(&split.path, DELIMS),
                quoted(&split.query, DELIMS),
            )
        };
        let mut resource = if path.is_empty() {
            "/".to_owned()
        } else {
            path
        };
        if !query.is_empty() {
            resource.push('?');
            resource.push_str(&query);
        }
        Ok(Self {
            secure,
            host,
            port,
            resource,
            user_info,
        })
    }

    /// The `Authorization` websockets sends for the user information:
    /// `Basic`, the user and the password in base64.
    ///
    /// # Errors
    ///
    /// The source's words of websockets' assertion where the user holds a
    /// colon, which Basic cannot carry (RFC 7617): `AssertionError`.
    pub(crate) fn authorization(&self) -> Result<Option<String>, String> {
        let Some((user, password)) = self.user_info.as_ref() else {
            return Ok(None);
        };
        if user.contains(':') {
            return Err(USER_WITH_A_COLON.to_owned());
        }
        let basic = STANDARD.encode(format!("{user}:{password}"));
        Ok(Some(format!("Basic {basic}")))
    }

    /// The host as websockets' `build_host` writes it: an IPv6 address
    /// within brackets, the port after it where it is asked for or is not
    /// the scheme's.
    pub(crate) fn host_written(&self, with_port: bool) -> String {
        let host = if self.host.parse::<Ipv6Addr>().is_ok() {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let default = if self.secure { 443 } else { 80 };
        if with_port || self.port != default {
            format!("{host}:{}", self.port)
        } else {
            host
        }
    }

    /// The URL the upgrade is asked at: its `Host` and its path written as
    /// websockets writes them.
    pub(crate) fn url(&self) -> String {
        let scheme = if self.secure { "wss" } else { "ws" };
        format!("{scheme}://{}{}", self.host_written(false), self.resource)
    }
}

/// Where the redirect to `location` leads from `uri`, which `from` reads:
/// the URI, and what it reads as.
///
/// # Errors
///
/// websockets' words of a redirect it does not follow: to a URI that is
/// no WebSocket's, or from `wss` to `ws` (`cannot follow redirect to
/// non-secure URI <uri>`).
pub(crate) fn redirected(
    uri: &str,
    from: &Target,
    location: &str,
) -> Result<(String, Target), String> {
    let next = joined(uri, location)?;
    let target = Target::read(&next)?;
    if from.secure && !target.secure {
        return Err(format!("cannot follow redirect to non-secure URI {next}"));
    }
    Ok((next, target))
}

#[cfg(test)]
mod tests {
    use super::{Target, redirected};

    #[test]
    fn a_uri_is_read_as_websockets_reads_it() {
        let target = Target::read("WS://Relay.Example:80?a=1").unwrap();
        assert_eq!(target.url(), "ws://relay.example/?a=1");
        assert_eq!(target.host_written(true), "relay.example:80");
        let v6 = Target::read("wss://[::1]:8443/relay").unwrap();
        assert_eq!(v6.url(), "wss://[::1]:8443/relay");
        let refused = |uri: &str| Target::read(uri).unwrap_err();
        assert_eq!(
            refused("http://h/"),
            "http://h/ isn't a valid URI: scheme isn't ws or wss"
        );
        assert_eq!(
            refused("ws:///x"),
            "ws:///x isn't a valid URI: hostname isn't provided"
        );
        assert_eq!(
            refused("ws://h/#f"),
            "ws://h/#f isn't a valid URI: fragment identifier is meaningless"
        );
        assert_eq!(
            refused("ws://u@h/"),
            "ws://h/ isn't a valid URI: username provided without password"
        );
    }

    // The words leave out the user information, which websockets sends as
    // Basic auth: by the rule a proxy's follows.
    #[test]
    fn a_uri_refused_is_worded_without_its_credentials() {
        let refused = |uri: &str| Target::read(uri).unwrap_err();
        assert_eq!(
            refused("ws://user:s3cret@h/#f"),
            "ws://h/#f isn't a valid URI: fragment identifier is meaningless"
        );
        let from = Target::read("ws://user:s3cret@h/").unwrap();
        assert_eq!(
            redirected("ws://user:s3cret@h/", &from, "/x#f").unwrap_err(),
            "ws://h/x#f isn't a valid URI: fragment identifier is meaningless"
        );
    }

    // Written with no host, by the rule a proxy's follows (RMK-2391).
    #[test]
    fn a_uri_with_no_host_puts_no_password_in_the_words() {
        let refused = |uri: &str| Target::read(uri).unwrap_err();
        for (uri, words) in [
            (
                "wss://user:s3cret#f",
                "wss://*** isn't a valid URI: fragment identifier is meaningless",
            ),
            (
                "ws://:s3cret/x",
                "ws://*** isn't a valid URI: hostname isn't provided",
            ),
            (
                "https://user:s3cret",
                "https://*** isn't a valid URI: scheme isn't ws or wss",
            ),
            (
                "wss://relay.local#f",
                "wss://relay.local#f isn't a valid URI: fragment identifier is meaningless",
            ),
            (
                "wss://user:12/s3cret#f",
                "wss://*** isn't a valid URI: fragment identifier is meaningless",
            ),
            (
                "ws://127.0.0.1:7777/relay#f",
                "ws://*** isn't a valid URI: fragment identifier is meaningless",
            ),
            (
                "ws://[::1]/relay#f",
                "ws://[::1]/relay#f isn't a valid URI: fragment identifier is meaningless",
            ),
            (
                "ws://[::1]:7777/relay#f",
                "ws://*** isn't a valid URI: fragment identifier is meaningless",
            ),
        ] {
            assert_eq!(refused(uri), words, "{uri}");
        }
    }

    #[test]
    fn a_secure_relay_is_not_redirected_to_ws() {
        let from = Target::read("wss://h/").unwrap();
        assert_eq!(
            redirected("wss://h/", &from, "ws://h/relay").unwrap_err(),
            "cannot follow redirect to non-secure URI ws://h/relay"
        );
        let plain = Target::read("ws://h/").unwrap();
        let (next, target) = redirected("ws://h/", &plain, "wss://h/relay").unwrap();
        assert_eq!((next.as_str(), target.secure), ("wss://h/relay", true));
    }
}
