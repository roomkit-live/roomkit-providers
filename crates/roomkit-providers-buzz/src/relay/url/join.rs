//! Python's `urljoin`, as websockets joins a redirect's `Location` to the
//! URI it was redirected from.

use super::{Split, uses_a_network_location};

/// `url` read against `base`, as Python's `urljoin(base, url)` reads it:
/// a URL of another scheme as it is, one with a network location of its
/// own as it writes it, any other within `base`, its dot segments taken
/// away.
///
/// # Errors
///
/// What `urlsplit` raises of either.
pub(crate) fn joined(base: &str, url: &str) -> Result<String, String> {
    if base.is_empty() {
        return Ok(url.to_owned());
    }
    if url.is_empty() {
        return Ok(base.to_owned());
    }
    let base = Split::of(base, "")?;
    let mut url_split = Split::of(url, &base.scheme)?;
    if url_split.scheme != base.scheme || !uses_relative(&url_split.scheme) {
        return Ok(url.to_owned());
    }
    if uses_a_network_location(&url_split.scheme) {
        if !url_split.netloc.is_empty() {
            return Ok(url_split.written());
        }
        url_split.netloc.clone_from(&base.netloc);
    }
    if url_split.path.is_empty() {
        url_split.path.clone_from(&base.path);
        if url_split.query.is_empty() {
            url_split.query.clone_from(&base.query);
        }
        return Ok(url_split.written());
    }
    url_split.path = resolved(&base.path, &url_split.path);
    Ok(url_split.written())
}

/// The path `path` names within `base`'s, its dot segments taken away.
fn resolved(base: &str, path: &str) -> String {
    let segments: Vec<&str> = if path.starts_with('/') {
        path.split('/').collect()
    } else {
        let mut parts: Vec<&str> = base.split('/').collect();
        if parts.last().is_some_and(|last| !last.is_empty()) {
            parts.pop();
        }
        parts.extend(path.split('/'));
        // The empty segments between the first and the last would write
        // slashes twice.
        let last = parts.len().saturating_sub(1);
        let kept = parts
            .iter()
            .enumerate()
            .filter(|(at, part)| *at == 0 || *at == last || !part.is_empty());
        kept.map(|(_, part)| *part).collect()
    };
    let mut kept: Vec<&str> = Vec::new();
    for segment in &segments {
        match *segment {
            ".." => {
                kept.pop();
            }
            "." => {}
            segment => kept.push(segment),
        }
    }
    if matches!(segments.last(), Some(&("." | ".."))) {
        kept.push("");
    }
    let joined = kept.join("/");
    if joined.is_empty() {
        "/".to_owned()
    } else {
        joined
    }
}

/// Whether a URL of `scheme` reads a relative one against it: Python's
/// `uses_relative`.
fn uses_relative(scheme: &str) -> bool {
    const SCHEMES: [&str; 20] = [
        "", "ftp", "http", "gopher", "nntp", "imap", "wais", "file", "https", "shttp", "mms",
        "prospero", "rtsp", "rtsps", "rtspu", "sftp", "svn", "svn+ssh", "ws", "wss",
    ];
    SCHEMES.contains(&scheme)
}

#[cfg(test)]
mod tests {
    use super::joined;

    #[test]
    fn a_location_is_joined_as_python_joins_it() {
        let base = "ws://127.0.0.1:1234";
        let cases = [
            ("relay", "ws://127.0.0.1:1234/relay"),
            ("/relay?x=1", "ws://127.0.0.1:1234/relay?x=1"),
            ("//127.0.0.1:99/x", "ws://127.0.0.1:99/x"),
            ("wss://127.0.0.1:2/a", "wss://127.0.0.1:2/a"),
            ("http://h", "http://h"),
            ("ws://H:80", "ws://H:80"),
        ];
        for (location, expected) in cases {
            assert_eq!(joined(base, location).unwrap(), expected, "{location}");
        }
        let nested = "ws://h/relay/v1";
        assert_eq!(joined(nested, "../other").unwrap(), "ws://h/other");
        assert_eq!(joined(nested, "./").unwrap(), "ws://h/relay/");
        assert_eq!(joined(nested, "../../..").unwrap(), "ws://h/");
        assert_eq!(joined(nested, "?q").unwrap(), "ws://h/relay/v1?q");
        assert_eq!(joined("ws://h/a/b/c", "..").unwrap(), "ws://h/a/");
        assert_eq!(joined("ws://h/a/b/c", ".").unwrap(), "ws://h/a/b/");
    }
}
