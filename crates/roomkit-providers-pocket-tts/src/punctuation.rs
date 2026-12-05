//! Apply the checkpoint's character translations before its `SentencePiece` tokenizer.
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Default, Debug, Deserialize)]
pub(super) struct Punctuation {
    #[serde(default)]
    replace_characters: BTreeMap<char, String>,
    #[serde(default)]
    remove_semicolons: bool,
}

impl Punctuation {
    pub(super) fn apply(&self, mut text: String) -> String {
        if !self.replace_characters.is_empty() {
            let mut translated = String::with_capacity(text.len());
            for c in text.chars() {
                if let Some(replacement) = self.replace_characters.get(&c) {
                    translated.push_str(replacement);
                } else {
                    translated.push(c);
                }
            }
            text = tidy(&translated);
        }
        if self.remove_semicolons {
            text = text.replace(';', ",");
        }
        text
    }
}

// Kyutai collapses whitespace after translation and discards the comma after
// terminal punctuation, e.g. when removing a closing quotation mark.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    let mut terminal = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if terminal && matches!(c, ',' | ';' | ':') {
            space = false;
            terminal = false;
            continue;
        }
        if space {
            out.push(' ');
        }
        out.push(c);
        space = false;
        terminal = matches!(c, '.' | '!' | '?' | '…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_export_decides_which_marks_to_translate() {
        let config: Punctuation = serde_json::from_value(serde_json::json!({
            "replace_characters":{"(":"", ")":"", "«":"", "»":"", "’":"'", ":":","},
            "remove_semicolons":true
        }))
        .unwrap();
        assert_eq!(
            config.apply("City (the capital) is here; it’s early.".into()),
            "City the capital is here, it's early."
        );
        assert_eq!(
            config.apply(" «Here?» ,  she said.".into()),
            "Here? she said."
        );
        assert_eq!(config.apply("()".into()), "");
        assert_eq!(Punctuation::default().apply("A (B); C".into()), "A (B); C");
    }
}
