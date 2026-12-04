//! The proxies a client sends through: what the environment names when the
//! client is built, read as the client of `RoomKit`'s Python providers
//! reads it, so that a host keeps the network it had.
//!
//! The variables are `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and
//! `NO_PROXY`, in any case, as Python's `urllib` and `httpx2` read them:
//!
//! - a name that ends in lower case (`http_proxy`) wins over the others,
//!   and set to nothing it unsets them;
//! - under `REQUEST_METHOD`, the mark of a CGI program, `HTTP_PROXY` is
//!   dropped unless its name ends in lower case, since a request's `Proxy`
//!   header would set it;
//! - a proxy written without a scheme is an `http` one; `ALL_PROXY` serves
//!   the scheme that has no proxy of its own;
//! - an entry of `NO_PROXY` exempts a name and what is under it, the hosts
//!   under a name when it starts with a dot or with `*.`, an address, the
//!   addresses of a range (`10.0.0.0/8`, `fd00::/8`), an IPv6 address in
//!   brackets, `localhost` alone, each on one port when it names one; `*`
//!   exempts everything, and an entry written as a URL is a pattern of
//!   Python's client. An entry that does not read is ignored, and the
//!   others still apply, as httpx2 2.17 does.
//!
//! What Python's client refuses when it is built is refused when this one
//! is: a proxy that is neither `http` nor `https`; a proxy that does not
//! read as a URL; an entry of `NO_PROXY` whose host Python's IDNA codec
//! does not read back, a host that holds `xn--` and is longer than 254
//! characters as httpx2 percent-encodes it (a space, `<`, `>`, `[`, `]` or
//! `^` counts three), or has a label not in that ASCII form that is empty,
//! starts or ends with a hyphen, has hyphens in its third and fourth
//! places, or holds a sign other than a letter, a digit or a hyphen
//! (`xn--bcher-kva.example`, which Python's client writes
//! `*xn--bcher-kva.example`; `https://a_b.xn--bcher-kva.example`). Nothing
//! of a variable is repeated in the refusal: a proxy's URL may carry
//! credentials.
//!
//! A proxy is held as its address and its credentials, apart ([`Proxy`]):
//! the user information of a variable is never written into a URL.

use std::collections::HashMap;
use std::fmt;

pub(crate) use self::dialed::{Credentials, Proxy};
use self::pattern::Pattern;
pub use self::python_url::idna_encoded;
use self::python_url::{Unread, is_an_ipv6_address};
pub(crate) use self::route::Route;
use crate::failure::Failure;

mod dialed;
mod pattern;
mod python_url;
mod route;

/// What marks a CGI program, whose `HTTP_PROXY` a request could set.
const CGI: &str = "REQUEST_METHOD";

/// The schemes a proxy is named for, in the order Python's client mounts
/// them.
const SCHEMES: [&str; 3] = ["http", "https", "all"];

/// A rule of the environment: the endpoints it applies to, and the proxy
/// they are reached through, or none when they are reached directly.
#[derive(Clone)]
struct Rule {
    pattern: Pattern,
    proxy: Option<Proxy>,
}

/// The proxies a client sends through, as the environment named them when
/// the client was built.
#[derive(Clone, Default)]
pub(crate) struct Proxies {
    /// The rules, the first that applies to an endpoint deciding for it.
    rules: Vec<Rule>,
}

impl fmt::Debug for Proxies {
    /// How many rules, and how many of them name a proxy: never a proxy's
    /// address, nor what it is given.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Proxies")
            .field("rules", &self.rules.len())
            .field("proxies", &self.named().count())
            .finish()
    }
}

/// What the proxy variables of an environment name, by the scheme each is
/// for, as Python's `urllib.request.getproxies_environment` reads them:
/// every name that ends in `_proxy` in any case, the scheme being what
/// stands before it in lower case (`HTTPS_PROXY` names `https`, `NO_PROXY`
/// names `no`), the last of them winning; then those that end in lower
/// case, which win over the others and unset them when empty. Under
/// `REQUEST_METHOD`, the mark of a CGI program, `http` is dropped unless a
/// name in lower case sets it.
///
/// `variables` are the environment's, in its order. Python's HTTP client
/// and Python's `websockets` both start from this reading, then each
/// decides by rules of its own which proxy serves a URL: the client's are
/// [`Client`](crate::Client)'s.
///
/// ```
/// let variables = [
///     ("HTTP_PROXY".to_owned(), "http://proxy.invalid:3128".to_owned()),
///     ("no_proxy".to_owned(), "example.org".to_owned()),
/// ];
/// let named = roomkit_providers_client::proxy_variables(variables);
/// assert_eq!(named["http"], "http://proxy.invalid:3128");
/// assert_eq!(named["no"], "example.org");
/// ```
pub fn proxy_variables(
    variables: impl IntoIterator<Item = (String, String)>,
) -> HashMap<String, String> {
    let mut proxies = HashMap::new();
    let mut read = Vec::new();
    let mut cgi = false;
    for (name, value) in variables {
        cgi |= name == CGI;
        let Some((scheme, ending)) = name.rsplit_once('_') else {
            continue;
        };
        if !ending.eq_ignore_ascii_case("proxy") {
            continue;
        }
        let scheme = scheme.to_lowercase();
        if !value.is_empty() {
            proxies.insert(scheme.clone(), value.clone());
        }
        read.push((ending == "proxy", scheme, value));
    }
    if cgi {
        proxies.remove("http");
    }
    for (_, scheme, value) in read.into_iter().filter(|(lower, ..)| *lower) {
        if value.is_empty() {
            proxies.remove(&scheme);
        } else {
            proxies.insert(scheme, value);
        }
    }
    proxies
}

/// The pattern an entry of `NO_PROXY` stands for, as httpx2 2.17's
/// `get_environment_proxies` writes it: an entry written as a URL is the
/// pattern itself; an address or a range is itself, an IPv6 one put in
/// brackets; `localhost`, an entry in brackets and one that starts with
/// `*.` are each one host; any other name stands for itself and what is
/// under it. A name with a slash stands for nothing: it is ignored.
fn exempted(entry: &str) -> Option<String> {
    let before_a_slash = entry.split('/').next().unwrap_or(entry);
    let has_a_slash = entry.contains('/');
    let one_host = entry.eq_ignore_ascii_case("localhost")
        || entry.starts_with('[')
        || (entry.starts_with("*.") && !has_a_slash);
    let pattern = if entry.contains("://") {
        entry.to_owned()
    } else if before_a_slash.parse::<std::net::Ipv4Addr>().is_ok() {
        format!("all://{entry}")
    } else if is_an_ipv6_address(before_a_slash) {
        match entry.split_once('/') {
            Some((address, range)) => format!("all://[{address}]/{range}"),
            // The `%` before a zone is written `%25` in a URL.
            None => format!("all://[{}]", entry.replace('%', "%25")),
        }
    } else if one_host {
        format!("all://{entry}")
    } else if !has_a_slash {
        format!("all://*{entry}")
    } else {
        return None;
    };
    Some(pattern)
}

/// `text` without the white space at its ends, as Python's `str.strip`
/// takes it: the four separators of the C0 controls are white space there.
fn stripped(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

impl Proxies {
    /// What the environment names now.
    ///
    /// # Errors
    ///
    /// The failure of a provider that cannot be built, for an environment
    /// Python's client refuses when it is built, or that this one does not
    /// read.
    pub(crate) fn of_the_environment() -> Result<Self, Failure> {
        let text = |value: std::ffi::OsString| value.to_string_lossy().into_owned();
        Self::read(std::env::vars_os().map(|(name, value)| (text(name), text(value))))
    }

    /// What `variables` name, the variables of an environment in its order.
    pub(crate) fn read(
        variables: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, Failure> {
        let named = proxy_variables(variables);
        let exempt = named.get("no").map(String::as_str).unwrap_or_default();
        let exempt: Vec<&str> = exempt.split(',').map(stripped).collect();
        // A star exempts everything, before any other text is read.
        if exempt.contains(&"*") {
            return Ok(Self::default());
        }
        // A rule written twice keeps its first place and its last proxy,
        // as the dictionary of Python's client does.
        let mut mounted: Vec<(String, Option<String>)> = Vec::new();
        let mut mount = |pattern: String, proxy: Option<String>| match mounted
            .iter_mut()
            .find(|(written, _)| *written == pattern)
        {
            Some((_, held)) => *held = proxy,
            None => mounted.push((pattern, proxy)),
        };
        for scheme in SCHEMES {
            if let Some(proxy) = named.get(scheme) {
                let has_a_scheme = proxy.contains("://");
                let proxy = if has_a_scheme {
                    proxy.clone()
                } else {
                    format!("http://{proxy}")
                };
                mount(format!("{scheme}://"), Some(proxy));
            }
        }
        for entry in exempt.into_iter().filter(|entry| !entry.is_empty()) {
            if let Some(pattern) = exempted(entry) {
                mount(pattern, None);
            }
        }
        let mut rules = Vec::with_capacity(mounted.len());
        for (pattern, proxy) in mounted {
            let pattern = match Pattern::of(&pattern) {
                Ok(pattern) => pattern,
                // Python's client drops a pattern its URL class refuses,
                // and keeps the others.
                Err(Unread::Invalid) => continue,
                Err(Unread::Unbuilt) => {
                    let unread = "an entry of NO_PROXY in the environment does not read";
                    return Err(Failure::unbuilt(unread));
                }
            };
            rules.push(Rule {
                pattern,
                proxy: proxy.as_deref().map(dialed::proxy_of).transpose()?,
            });
        }
        // The sort keeps the order of the rules of one rank.
        rules.sort_by_key(|rule| rule.pattern.rank);
        Ok(Self { rules })
    }

    /// The proxy a request for `url` is sent through, with the place of
    /// the rule that names it: `None` when it is sent directly.
    pub(crate) fn for_url(&self, url: &reqwest::Url) -> Option<(usize, &Proxy)> {
        let mut rules = self.rules.iter().enumerate();
        let (place, rule) = rules.find(|(_, rule)| rule.pattern.applies_to(url))?;
        Some((place, rule.proxy.as_ref()?))
    }

    /// The proxies, each with the place of the rule that names it.
    pub(crate) fn named(&self) -> impl Iterator<Item = (usize, &Proxy)> {
        let rules = self.rules.iter().enumerate();
        rules.filter_map(|(place, rule)| Some((place, rule.proxy.as_ref()?)))
    }
}

#[cfg(test)]
mod tests;
