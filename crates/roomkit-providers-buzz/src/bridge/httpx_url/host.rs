//! A URL's host as httpx's `encode_host` writes it, or refuses it.

use std::borrow::Cow;
use std::net::Ipv6Addr;

use idna::uts46::{AsciiDenyList, DnsLength, Hyphens, Uts46};

use super::Refusal;
use crate::relay::quoted;

/// The signs httpx writes as they are in a name in ASCII, beside the
/// unreserved ones.
const HOST_SAFE: &str = "!$&'()*+,;=\"`{}%|\\";

/// Whether `host` is four numbers between dots, which httpx reads as an
/// IPv4 address.
fn ipv4_styled(host: &str) -> bool {
    let numbers: Vec<&str> = host.split('.').collect();
    let number = |part: &&str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    numbers.len() == 4 && numbers.iter().all(number)
}

/// Whether Python's `IPv4Address` reads `host`, four numbers between dots:
/// each of three digits at most, without a leading zero, up to 255.
fn ipv4(host: &str) -> bool {
    host.split('.').all(|octet| {
        let leading_zero = octet.len() > 1 && octet.starts_with('0');
        octet.len() <= 3 && !leading_zero && octet.parse::<u8>().is_ok()
    })
}

/// Whether Python's `IPv6Address` reads `address`: an address, then, after
/// a `%`, a zone that is neither empty nor holds another `%`.
fn ipv6(address: &str) -> bool {
    let (address, zone) = match address.split_once('%') {
        Some((address, zone)) => (address, Some(zone)),
        None => (address, None),
    };
    let zoned = zone.is_none_or(|zone| !zone.is_empty() && !zone.contains('%'));
    zoned && address.parse::<Ipv6Addr>().is_ok()
}

/// `host` as httpx's `encode_host` writes it: an address as it is (an IPv6
/// one out of its brackets), a name in ASCII in lower case and encoded, any
/// other name in IDNA.
pub(super) fn host_of(host: &str) -> Result<String, Refusal> {
    if host.is_empty() {
        return Ok(String::new());
    }
    if ipv4_styled(host) {
        return if ipv4(host) {
            Ok(host.to_owned())
        } else {
            Err(Refusal::Ipv4)
        };
    }
    let inside = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    if let Some(inside) = inside {
        return if ipv6(inside) {
            Ok(inside.to_owned())
        } else {
            Err(Refusal::Ipv6)
        };
    }
    if host.is_ascii() {
        return Ok(quoted(&host.to_ascii_lowercase(), HOST_SAFE));
    }
    let lower = host.to_lowercase();
    let ascii = Uts46::new().to_ascii(
        lower.as_bytes(),
        AsciiDenyList::STD3,
        Hyphens::Check,
        DnsLength::Verify,
    );
    ascii.map(Cow::into_owned).map_err(|_| Refusal::Idna)
}
