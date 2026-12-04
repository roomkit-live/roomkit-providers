//! A range of `NO_PROXY` (`10.0.0.0/8`, `fd00::/8`), as httpx2 2.17's
//! `URLPattern` reads it: a pattern whose host is an address and whose
//! whole path is the length of a prefix.

use std::net::{IpAddr, Ipv4Addr};

use crate::proxy::python_url::{Host, Int, Read, Unread, int_of};

/// `path` without its `.` and `..` segments, as Python's `normalize_path`
/// writes it.
fn normalized(path: &str) -> String {
    let dotted = |segment: &str| matches!(segment, "." | "..");
    if !path.split('/').any(dotted) {
        return path.to_owned();
    }
    let mut kept: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "." => {}
            ".." if kept.is_empty() || kept == [""] => {}
            ".." => {
                kept.pop();
            }
            _ => kept.push(segment),
        }
    }
    kept.join("/")
}

/// The addresses of a range: an address, and the length of the prefix
/// they share with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Network {
    address: IpAddr,
    pub(super) prefix: u8,
}

impl Network {
    /// The bits of an address of the range.
    pub(super) fn bits(&self) -> u8 {
        if self.address.is_ipv4() { 32 } else { 128 }
    }

    /// Whether `address` is one of the range's: an address of the same
    /// version, which shares its prefix.
    pub(super) fn holds(&self, address: IpAddr) -> bool {
        let (ours, theirs) = match (self.address, address) {
            (IpAddr::V4(ours), IpAddr::V4(theirs)) => {
                (u128::from(u32::from(ours)), u128::from(u32::from(theirs)))
            }
            (IpAddr::V6(ours), IpAddr::V6(theirs)) => (u128::from(ours), u128::from(theirs)),
            _ => return false,
        };
        let free = u32::from(self.bits().saturating_sub(self.prefix));
        (ours ^ theirs).checked_shr(free).unwrap_or(0) == 0
    }
}

/// The range `written`, read as `read`, names, as Python's `URLPattern`
/// reads it: one whose host is an address and whose path is more than a
/// slash. Such a pattern is a range only as an address, a slash and the
/// length of a prefix at its end, in at most 4,300 ASCII digits, with no
/// `@` nor `%` in it (`all://10.0.0.0/8`, `all://[fd00::]/8`); any other is
/// refused.
pub(super) fn network_of(written: &str, read: &Read<'_>) -> Result<Option<Network>, Unread> {
    let address = match &read.host {
        Host::Name(name) => match name.parse::<Ipv4Addr>() {
            Ok(address) => Some(IpAddr::V4(address)),
            Err(_) => return Ok(None),
        },
        Host::V6(address, _) => Some(IpAddr::V6(*address)),
        // An address with a zone is no range: its `%` refuses it below.
        Host::Zoned(_) => None,
        Host::Absent | Host::International(_) => return Ok(None),
    };
    let path = read.path.split(['?', '#']).next().unwrap_or_default();
    let path = normalized(path);
    let prefix = path.strip_prefix('/').unwrap_or(&path);
    if prefix.is_empty() {
        return Ok(None);
    }
    let at_the_end = format!("{}/{prefix}", read.host_written);
    // Python reads the length with `int`, after ASCII digits alone.
    let digits = int_of(prefix) == Int::Digits;
    if written.contains(['@', '%']) || !digits || !written.ends_with(&at_the_end) {
        return Err(Unread::Invalid);
    }
    // Zeros before the length are no part of it.
    let length = prefix.trim_start_matches('0');
    let length = if length.is_empty() {
        Some(0)
    } else {
        length.parse().ok()
    };
    let network = address
        .zip(length)
        .map(|(address, prefix)| Network { address, prefix });
    let network = network.filter(|network| network.prefix <= network.bits());
    network.map(Some).ok_or(Unread::Invalid)
}
