//! Keep each call to the model under its limit of 30 seconds of speech.
use crate::config::base;

/// Whether there is a word to say. Neither an emoji nor a rule is one, and
/// the library refuses a text without any.
pub(crate) fn has_words(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// Split a complete text at its sentences, as few times as the limit allows.
pub(crate) fn passages(text: &str, language: &str) -> Vec<String> {
    // About 20 seconds at a usual pace, which leaves room for numbers that
    // take longer to say than to write.
    let limit = match base(language).as_str() {
        "zh" | "ja" => 90,
        "ko" => 120,
        _ => 280,
    };
    let mut passages = Vec::new();
    let mut rest = text.trim();
    while let Some(end) = cut(rest, limit) {
        let (passage, tail) = rest.split_at(end);
        passages.push(passage.trim().to_owned());
        rest = tail.trim();
    }
    passages.push(rest.to_owned());
    passages.retain(|passage| has_words(passage));
    passages
}

/// Where to cut a text longer than `limit` characters: after its last
/// sentence, else its last clause, else its last word that fits.
fn cut(text: &str, limit: usize) -> Option<usize> {
    let (end, _) = text.char_indices().nth(limit)?;
    let (mut sentence, mut clause, mut word) = (None, None, None);
    let mut previous = ' ';
    for (at, c) in text.char_indices().take(limit) {
        let after = at + c.len_utf8();
        if matches!(c, '\n' | '。' | '！' | '？')
            || (c.is_whitespace() && matches!(previous, '.' | '!' | '?' | '…'))
        {
            sentence = Some(after);
        } else if matches!(c, '，' | '、' | '；')
            || (c.is_whitespace() && matches!(previous, ',' | ';' | ':'))
        {
            clause = Some(after);
        } else if c.is_whitespace() {
            word = Some(after);
        }
        previous = c;
    }
    sentence.or(clause).or(word).or(Some(end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_within_the_limit_stays_whole() {
        let text = " Hello. The café opens at 3:30 pm, come in ! ";
        assert_eq!(passages(text, "fr-CA"), [text.trim()]);
    }

    #[test]
    fn text_without_a_word_is_silence() {
        for text in ["", "  ", "…", "👍", "---", "« ! »"] {
            assert!(passages(text, "fr").is_empty(), "{text}");
        }
    }

    #[test]
    fn long_text_is_cut_at_sentences_then_clauses_then_words() {
        let sentence = "A naïve sentence of a little over fifty characters. ";
        for (unit, end) in [
            (sentence.to_owned(), "characters."),
            (sentence.replace('.', ","), "characters,"),
            // Without punctuation, at any word: the join below has them whole.
            (sentence.replace('.', ""), ""),
        ] {
            let text = unit.repeat(20);
            let parts = passages(&text, "fr");
            assert!(parts.len() > 1);
            assert!(parts.iter().all(|p| p.chars().count() <= 280));
            assert!(parts.iter().all(|p| p.ends_with(end)), "{parts:?}");
            assert_eq!(parts.join(" "), text.trim());
        }
    }

    #[test]
    fn text_without_spaces_keeps_every_character() {
        for text in ["今天天气很好。".repeat(40), "漢".repeat(200)] {
            let parts = passages(&text, "zh");
            assert!(parts.len() > 1 && parts.iter().all(|p| p.chars().count() <= 90));
            assert_eq!(parts.concat(), text);
        }
    }
}
