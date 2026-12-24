//! Bound the text passed to a single offline inference without splitting UTF-8.
pub(super) fn split(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for paragraph in text.split("\n\n") {
        let mut rest = paragraph.trim();
        while !rest.is_empty() {
            let Some((limit, _)) = rest.char_indices().nth(300) else {
                parts.push(rest.to_owned());
                break;
            };
            let (head, _) = rest.split_at(limit);
            let sentence = head
                .match_indices(char::is_whitespace)
                .rev()
                .find(|(i, _)| head.split_at(*i).0.ends_with(['.', '!', '?']));
            let end = sentence
                .map(|(i, _)| i)
                .or_else(|| head.rfind(char::is_whitespace))
                .unwrap_or(limit);
            let (part, tail) = rest.split_at(end);
            parts.push(part.trim_end().to_owned());
            rest = tail.trim_start();
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::split;
    #[test]
    fn paragraphs_and_short_fragments() {
        assert_eq!(split("  "), Vec::<String>::new());
        assert_eq!(split("Hi. OK!\n\nYes?"), ["Hi. OK!", "Yes?"]);
    }
    #[test]
    fn prefers_sentences_then_words_and_preserves_long_unicode_tokens() {
        let text = format!("First. {} {}", "more ".repeat(70), "é".repeat(333));
        let parts = split(&text);
        assert_eq!(parts[0], "First.");
        assert!(
            parts
                .iter()
                .all(|s| s.chars().count() <= 300 && !s.is_empty())
        );
        assert_eq!(parts.concat().replace(' ', ""), text.replace(' ', ""));
    }
}
