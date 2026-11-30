//! The name a code block sent as a file takes: telegramify-markdown's
//! `get_filename` (`code_file.py`).

#![expect(
    clippy::indexing_slicing,
    clippy::string_slice,
    reason = "a port of Python's pattern over a run of ASCII characters: each index is within \
              the run"
)]

/// The extension of each language telegramify-markdown knows:
/// `default_language_to_ext`.
const EXTENSIONS: &[(&str, &str)] = &[
    ("bash", "sh"),
    ("c", "c"),
    ("c++", "cpp"),
    ("css", "css"),
    ("dart", "dart"),
    ("dockerfile", "dockerfile"),
    ("dotenv", "env"),
    ("go", "go"),
    ("graphql", "graphql"),
    ("groovy", "groovy"),
    ("html", "html"),
    ("java", "java"),
    ("javascript", "js"),
    ("json", "json"),
    ("jsx", "jsx"),
    ("kotlin", "kt"),
    ("markdown", "md"),
    ("perl", "pl"),
    ("php", "php"),
    ("plaintext", "txt"),
    ("python", "py"),
    ("r", "r"),
    ("ruby", "rb"),
    ("rust", "rs"),
    ("scala", "scala"),
    ("shell", "sh"),
    ("sql", "sql"),
    ("swift", "swift"),
    ("toml", "toml"),
    ("tsx", "tsx"),
    ("typescript", "ts"),
    ("xml", "xml"),
    ("yaml", "yaml"),
];

/// Python's `get_ext(language)`: the language's extension, `txt` for one
/// it does not know.
fn extension(language: &str) -> &'static str {
    let lower = language.to_lowercase();
    let found = EXTENSIONS.binary_search_by(|(name, _)| (*name).cmp(lower.as_str()));
    found.map_or("txt", |at| EXTENSIONS[at].1)
}

/// Whether `c` is in `[a-zA-Z0-9_\-\.]`.
fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// Python's `extract_valid_filename(line)`: the first match of
/// `[a-zA-Z0-9_\-\.]+\.[a-zA-Z0-9]+` whose `Path` has a suffix.
fn valid_filename(line: &str) -> Option<&str> {
    let mut rest = line;
    while let Some(start) = rest.find(name_char) {
        let run_length = rest[start..]
            .find(|c: char| !name_char(c))
            .unwrap_or(rest.len() - start);
        let run = &rest[start..start + run_length];
        // The pattern is greedy: the match is the longest prefix of the run
        // that ends in a dot and at least one letter or digit.
        if let Some(matched) = longest_match(run)
            && has_suffix(matched)
        {
            return Some(matched);
        }
        rest = &rest[start + run_length.max(1)..];
    }
    None
}

/// The longest prefix of `run` (a run of name characters) that is
/// `[...]+\.[a-zA-Z0-9]+`: what Python's greedy pattern matches at the
/// run's start; else `None`.
fn longest_match(run: &str) -> Option<&str> {
    let bytes = run.as_bytes();
    (2..=bytes.len()).rev().find_map(|end| {
        let candidate = &bytes[..end];
        let tail = candidate
            .iter()
            .rev()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        let dot = end.checked_sub(tail + 1)?;
        (tail > 0 && dot > 0 && candidate[dot] == b'.').then(|| &run[..end])
    })
}

/// Whether Python's `Path(name).suffix` is not empty: a dot that is
/// neither the name's first character nor its last.
fn has_suffix(name: &str) -> bool {
    name.rfind('.')
        .is_some_and(|dot| dot > 0 && dot + 1 < name.len())
}

/// Python's `get_filename(code, language)`: a file name written in the
/// code's first two lines, kept where it ends in the language's extension
/// and is at most 24 characters, else given that extension; `readable.`
/// and the extension where the code names none.
pub(super) fn file_name(code: &str, language: &str) -> String {
    let stripped = super::python::strip(code);
    let sample: String = stripped
        .split('\n')
        .take(2)
        .collect::<String>()
        .replace('\\', "");
    let ext = extension(language);
    match valid_filename(&sample) {
        Some(name) if name.ends_with(&format!(".{ext}")) && name.chars().count() <= 24 => {
            name.to_owned()
        }
        Some(name) => format!("{name}.{ext}"),
        None => format!("readable.{ext}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Python: get_filename("# main.py", "python") is "main.py"; its two
    // first lines are joined with nothing between them, so "# main.py\n
    // print()" names "main.pyprint.py"; with no name, "readable.py"; a name
    // of another extension gets the language's.
    #[test]
    fn a_code_block_is_named_as_python_names_it() {
        assert_eq!(file_name("# main.py", "python"), "main.py");
        assert_eq!(file_name("# main.py\nprint()", "python"), "main.pyprint.py");
        assert_eq!(file_name("print()", "python"), "readable.py");
        assert_eq!(file_name("// app.js", "rust"), "app.js.rs");
        assert_eq!(file_name("x", "cobol"), "readable.txt");
    }
}
