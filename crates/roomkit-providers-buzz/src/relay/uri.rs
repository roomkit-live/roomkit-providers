//! The relay's WebSocket URI as websockets' `parse_uri` reads it, and the
//! redirect websockets follows from it.

use std::net::Ipv6Addr;

use super::url::{Split, joined};

/// The statuses of a redirect websockets follows, where the answer names a
/// `Location`.
pub(crate) const REDIRECTS: [u16; 6] = [300, 301, 302, 303, 307, 308];

/// A WebSocket URI: websockets' `WebSocketURI`.
#[derive(Clone, Debug, PartialEq, Eq)]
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
}

impl Target {
    /// `uri` as websockets' `parse_uri` reads it.
    ///
    /// # Errors
    ///
    /// websockets' words of a URI it refuses (`<uri> isn't a valid URI:
    /// scheme isn't ws or wss`), Python's of one `urlsplit` refuses.
    pub(crate) fn read(uri: &str) -> Result<Self, String> {
        let invalid = |reason: &str| format!("{uri} isn't a valid URI: {reason}");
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
        if let Some((_, None)) = split.user_information() {
            return Err(invalid("username provided without password"));
        }
        let mut resource = if split.path.is_empty() {
            "/".to_owned()
        } else {
            split.path.clone()
        };
        if !split.query.is_empty() {
            resource.push('?');
            resource.push_str(&split.query);
        }
        Ok(Self {
            secure,
            host,
            port,
            resource,
        })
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
            "ws://u@h/ isn't a valid URI: username provided without password"
        );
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
