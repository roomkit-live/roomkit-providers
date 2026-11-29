//! Whether a host names this machine, as Python's `_is_loopback_host`
//! decides it: by one of three names, or by an address read as
//! `socket.inet_aton` (glibc's) or `ipaddress.IPv6Address` reads it.

use std::net::{Ipv4Addr, Ipv6Addr};

use crate::public_url::LOCALHOST_NAMES;

/// Whether `hostname`, as `urlsplit` reads it, names this machine.
///
/// # Errors
///
/// Python's words for a host that holds a NUL, which `socket.inet_aton`
/// refuses to read.
pub(super) fn is_loopback_host(hostname: &str) -> Result<bool, String> {
    let host = hostname.trim_end_matches('.').to_lowercase();
    if LOCALHOST_NAMES.contains(&host.as_str()) {
        return Ok(true);
    }
    if host.contains('\0') {
        return Err("embedded null character".to_owned());
    }
    if let Some(address) = inet_aton(&host) {
        return Ok(address.is_loopback());
    }
    Ok(scoped_ipv6(&host).is_some_and(is_loopback_v6))
}

/// Python's `IPv6Address.is_loopback`: `::1`, or an IPv4-mapped address
/// whose IPv4 address is a loopback one.
fn is_loopback_v6(address: Ipv6Addr) -> bool {
    match address.to_ipv4_mapped() {
        Some(mapped) => mapped.is_loopback(),
        None => address == Ipv6Addr::LOCALHOST,
    }
}

/// The address `text` spells as `ipaddress.IPv6Address` reads it: an IPv6
/// address, then a zone (`%eth0`) that is neither empty nor holds another
/// `%`.
pub(super) fn scoped_ipv6(text: &str) -> Option<Ipv6Addr> {
    let address = match text.split_once('%') {
        Some((address, zone)) if !zone.is_empty() && !zone.contains('%') => address,
        Some(_) => return None,
        None => text,
    };
    address.parse().ok()
}

/// The address `text` spells as `ipaddress.IPv4Address` reads it: four
/// decimal parts, none past 255, none of more than three digits, none that
/// starts with a zero but `0` itself.
pub(super) fn strict_ipv4(text: &str) -> Option<Ipv4Addr> {
    let mut octets = [0_u8; 4];
    let mut parts = text.split('.');
    for octet in &mut octets {
        let part = parts.next()?;
        let decimal =
            !part.is_empty() && part.len() <= 3 && part.bytes().all(|b| b.is_ascii_digit());
        if !decimal || (part.len() > 1 && part.starts_with('0')) {
            return None;
        }
        *octet = part.parse().ok()?;
    }
    parts.next().is_none().then(|| Ipv4Addr::from(octets))
}

/// The address `text` spells as glibc's `inet_aton` reads it: one to four
/// parts between dots, each decimal, octal (`0` first) or hexadecimal
/// (`0x` first), the last filling the bytes the others leave; the address
/// may be followed by a white space and anything after it.
fn inet_aton(text: &str) -> Option<Ipv4Addr> {
    let bytes = text.as_bytes();
    let mut parts: Vec<u32> = Vec::with_capacity(3);
    let mut at = 0;
    let last = loop {
        if !bytes.get(at).is_some_and(u8::is_ascii_digit) {
            return None;
        }
        let (value, end) = number(bytes, at)?;
        at = end;
        if bytes.get(at) != Some(&b'.') {
            break value;
        }
        if parts.len() > 2 || value > 0xff {
            return None;
        }
        parts.push(value);
        at += 1;
    };
    if bytes
        .get(at)
        .is_some_and(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'))
    {
        return None;
    }
    let most = [u32::MAX, 0x00ff_ffff, 0xffff, 0xff]
        .get(parts.len())
        .copied()?;
    if last > most {
        return None;
    }
    let shifted = parts
        .iter()
        .zip([24, 16, 8])
        .fold(last, |address, (part, shift)| address | (part << shift));
    Some(Ipv4Addr::from(shifted))
}

/// The number `strtoul(text, &end, 0)` reads at `at`, where a digit stands,
/// and where it ends; `None` past 32 bits.
fn number(bytes: &[u8], at: usize) -> Option<(u32, usize)> {
    let hex_digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_hexdigit);
    let zero = bytes.get(at) == Some(&b'0');
    let prefixed = zero && matches!(bytes.get(at + 1), Some(b'x' | b'X'));
    let (radix, start) = if prefixed && hex_digit(at + 2) {
        (16, at + 2)
    } else if zero {
        (8, at)
    } else {
        (10, at)
    };
    let mut value: u64 = 0;
    let mut end = start;
    while let Some(digit) = bytes
        .get(end)
        .and_then(|byte| char::from(*byte).to_digit(radix))
    {
        value = value
            .checked_mul(u64::from(radix))?
            .checked_add(u64::from(digit))?;
        end += 1;
    }
    Some((u32::try_from(value).ok()?, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The forms glibc reads, and the ones it refuses.
    #[test]
    fn an_address_is_read_as_glibc_reads_it() {
        let read = |text: &str| inet_aton(text).map(|address| address.to_string());
        assert_eq!(read("127.1").as_deref(), Some("127.0.0.1"));
        assert_eq!(read("0x7f.1").as_deref(), Some("127.0.0.1"));
        assert_eq!(read("0177.0.0.1").as_deref(), Some("127.0.0.1"));
        assert_eq!(read("2130706433").as_deref(), Some("127.0.0.1"));
        assert_eq!(read("127.0.0.1\u{b}x").as_deref(), Some("127.0.0.1"));
        for refused in [
            "0x",
            "08",
            "1.2.3.4.5",
            "4294967296",
            "127.16777216",
            "1..2",
            ".1",
            "1.",
        ] {
            assert_eq!(read(refused), None, "{refused}");
        }
    }
}
