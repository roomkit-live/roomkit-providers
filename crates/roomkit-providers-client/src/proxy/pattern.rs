//! The endpoints a rule of the environment applies to, read as httpx2
//! 2.17's `URLPattern` reads its text, quirks included, so that the same
//! environment sends the same requests through the same proxies: a star
//! stands for other names at the start of a host alone, an address whose
//! whole path is the length of a prefix (`all://10.0.0.0/8`,
//! `all://[fd00::]/8`) is a range.
//!
//! One point is this client's own. An endpoint is compared as the HTTP
//! client dials it, where Python compares the text of its URL: the client
//! has one writing for an address, so a pattern that names an IPv4 address
//! written short (`127.1`), or a range, applies to the address an endpoint
//! written short stands for.

use std::cmp::Reverse;
use std::net::{IpAddr, Ipv6Addr};

use self::range::{Network, network_of};
use super::python_url::{Host, Unread, read};

mod range;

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

/// The hosts a pattern's `host` names, and the length Python sorts the
/// pattern by: that of the host as Python writes it, nothing for every host.
fn hosts_of(host: &Host) -> Result<(Hosts, usize), Unread> {
    if host.undecoded() {
        return Err(Unread::Unbuilt);
    }
    let name = match host {
        Host::Absent => return Ok((Hosts::Every, 0)),
        Host::V6(address, length) => return Ok((Hosts::Address(*address), *length)),
        Host::Zoned(zoned) => return Ok((Hosts::Zoned, zoned.chars().count())),
        Host::International(_) => return Err(Unread::Unbuilt),
        Host::Name(name) => name,
    };
    if name == "*" {
        return Ok((Hosts::Every, 0));
    }
    let hosts = if let Some(domain) = name.strip_prefix("*.") {
        Hosts::Under(domain.to_owned())
    } else if let Some(domain) = name.strip_prefix('*') {
        Hosts::AtOrUnder(domain.to_owned())
    } else {
        Hosts::Named(name.clone())
    };
    Ok((hosts, name.len()))
}

impl Pattern {
    /// The pattern `written` is, a URL whose scheme may be `all` and whose
    /// host may start with a star, or be a range.
    ///
    /// # Errors
    ///
    /// [`Unread::Invalid`] for a text Python's URL class refuses (see
    /// [`read`]), a range that does not read among them.
    /// [`Unread::Unbuilt`] for a host Python's IDNA codec does not read
    /// back (see [`Host::undecoded`]), which Python's client fails on when
    /// it is built; and for a name that holds a character past ASCII or a
    /// port written otherwise than in ASCII digits, which this client does
    /// not read.
    pub(super) fn of(written: &str) -> Result<Self, Unread> {
        let read = read(written)?;
        let (hosts, length) = hosts_of(&read.host)?;
        let (hosts, kind, past_the_prefix, length) = match network_of(written, &read)? {
            Some(network) => {
                let past = network.bits().saturating_sub(network.prefix);
                (Hosts::Network(network), 1, past, 0)
            }
            None if length > 0 => (hosts, 0, 0, length),
            None => (hosts, 2, 0, 0),
        };
        // A port Python's client reads and this one does not refuses a
        // pattern Python's client takes: one it ignores is ignored first.
        let port = read.port.number()?;
        let scheme = Some(read.scheme).filter(|scheme| !scheme.is_empty() && scheme != "all");
        let scheme_length = scheme.as_ref().map_or(0, String::len);
        Ok(Self {
            scheme,
            hosts,
            port,
            rank: (
                port.is_none(),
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
