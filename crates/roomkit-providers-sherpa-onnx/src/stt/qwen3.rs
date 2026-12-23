//! Qwen3-ASR prompts use language names. A bare code can be ignored by
//! the decoder even when the runtime accepts it as a stream option.
use roomkit::ChannelError;

const LANGUAGES: &[(&str, &str)] = &[
    ("ar", "Arabic"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("de", "German"),
    ("el", "Greek"),
    ("en", "English"),
    ("es", "Spanish"),
    ("fa", "Persian"),
    ("fi", "Finnish"),
    ("fil", "Filipino"),
    ("fr", "French"),
    ("hi", "Hindi"),
    ("hu", "Hungarian"),
    ("id", "Indonesian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("mk", "Macedonian"),
    ("ms", "Malay"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sv", "Swedish"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("vi", "Vietnamese"),
    ("yue", "Cantonese"),
    ("zh", "Chinese"),
];

pub(super) fn language(hint: &str) -> Result<Option<&'static str>, ChannelError> {
    let hint = hint.trim();
    if hint.is_empty() || hint.eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    let code = hint.split(['-', '_']).next().unwrap_or_default();
    let name = LANGUAGES
        .iter()
        .find(|(id, name)| id.eq_ignore_ascii_case(code) || name.eq_ignore_ascii_case(hint));
    name.map(|(_, name)| Some(*name))
        .ok_or_else(|| super::input_error("unsupported Qwen3-ASR language"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qwen_uses_canonical_names_or_no_prompt() {
        for &(code, name) in LANGUAGES {
            assert_eq!(language(code).unwrap(), Some(name));
            assert_eq!(language(name).unwrap(), Some(name));
        }
        assert_eq!(language("fr-CA").unwrap(), Some("French"));
        assert_eq!(language("EN_us").unwrap(), Some("English"));
        assert_eq!(language("auto").unwrap(), None);
        assert_eq!(language("").unwrap(), None);
        assert!(language("unknown").is_err());
    }
}
