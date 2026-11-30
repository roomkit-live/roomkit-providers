//! The media type httpx names a file part by: Python's
//! `mimetypes.guess_type(filename)[0]`, or `application/octet-stream`
//! where it guesses none.
//!
//! One difference is named: Python's `mimetypes` also reads the host's
//! `mime.types` files (`/etc/mime.types`...), which name more extensions
//! than its own table (`.yaml`, `.toml`, `.rs` on Ubuntu); this port reads
//! Python's own table alone, so such a file is sent as
//! `application/octet-stream` where Python on that host names it.

mod tables;

/// What httpx names a file of no other type.
const OCTET_STREAM: &str = "application/octet-stream";

fn lookup(table: &[(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    let found = table.binary_search_by(|(k, _)| (*k).cmp(key));
    found.ok().and_then(|at| table.get(at)).map(|entry| entry.1)
}

/// Python's `posixpath.splitext(path)`: the path and its extension, from
/// its last dot, a dot that only leads the name standing for no
/// extension.
#[expect(
    clippy::string_slice,
    reason = "each position is that of an ASCII character the path holds (`/` or `.`)"
)]
fn splitext(path: &str) -> (&str, &str) {
    let name_start = path.rfind('/').map_or(0, |slash| slash + 1);
    let Some(dot) = path.rfind('.').filter(|&dot| dot >= name_start) else {
        return (path, "");
    };
    if path[name_start..dot].chars().all(|c| c == '.') {
        return (path, "");
    }
    (&path[..dot], &path[dot..])
}

/// The media type httpx sends a file named `file_name` with.
pub(crate) fn content_type(file_name: &str) -> &'static str {
    guessed(file_name).unwrap_or(OCTET_STREAM)
}

/// Python's `MimeTypes._guess_file_type(path, strict=True)`'s type.
fn guessed(path: &str) -> Option<&'static str> {
    let (base, ext) = splitext(path);
    guessed_from(base, ext)
}

/// Python's guess from a path split as `base` and `ext`: an extension that
/// stands for two (`.tgz`) read as them, an encoding's (`.gz`) passed over,
/// then the type of what is left.
fn guessed_from(base: &str, ext: &str) -> Option<&'static str> {
    if let Some(next) = lookup(tables::SUFFIXES, &ext.to_lowercase()) {
        let joined = format!("{base}{next}");
        let (base, ext) = splitext(&joined);
        return guessed_from(base, ext);
    }
    let ext = if lookup(tables::ENCODINGS, ext).is_some() {
        splitext(base).1
    } else {
        ext
    };
    lookup(tables::TYPES, &ext.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Python 3.13 with no system file read: readable.py is text/x-python,
    // x.tar.gz application/x-tar, x.tgz the same through its suffix,
    // readable.rs nothing (application/octet-stream to httpx), .env no
    // extension.
    #[test]
    fn a_file_is_named_as_python_s_own_table_names_it() {
        assert_eq!(content_type("readable.py"), "text/x-python");
        assert_eq!(content_type("x.tar.gz"), "application/x-tar");
        assert_eq!(content_type("x.tgz"), "application/x-tar");
        assert_eq!(content_type("readable.rs"), OCTET_STREAM);
        assert_eq!(content_type(".env"), OCTET_STREAM);
        assert_eq!(content_type("README.TXT"), "text/plain");
    }
}
