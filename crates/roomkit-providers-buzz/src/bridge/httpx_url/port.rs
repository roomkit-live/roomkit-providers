//! A URL's port as httpx's `normalize_port` reads it, or refuses it.

use super::Refusal;
use crate::json::python_strip;

/// The port `written` names, as httpx's `normalize_port` reads it under
/// `scheme`, as written: none when it is empty or the scheme's own; else
/// the number Python's `int` reads, in its digits.
pub(super) fn port_of(written: &str, scheme: &str) -> Result<Option<String>, Refusal> {
    if written.is_empty() {
        return Ok(None);
    }
    let text = python_strip(written);
    if !text.is_ascii() {
        // `int` reads signs, digits and underscores, and nothing else.
        let read = |sign: char| sign.is_numeric() || matches!(sign, '_' | '+' | '-');
        let refusal = if text.chars().all(read) {
            Refusal::Undecided
        } else {
            Refusal::Port
        };
        return Err(refusal);
    }
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let well_formed = !digits.is_empty()
        && !digits.starts_with('_')
        && !digits.ends_with('_')
        && !digits.contains("__")
        && digits.bytes().all(|b| b.is_ascii_digit() || b == b'_');
    if !well_formed {
        return Err(Refusal::Port);
    }
    let digits: String = digits.chars().filter(|c| *c != '_').collect();
    let number = match digits.trim_start_matches('0') {
        "" => "0".to_owned(),
        digits if negative => format!("-{digits}"),
        digits => digits.to_owned(),
    };
    let own = match scheme {
        "ftp" => "21",
        "http" | "ws" => "80",
        "https" | "wss" => "443",
        _ => "",
    };
    Ok(Some(number).filter(|number| number != own))
}
