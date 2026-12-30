//! Find French wake phrases among recognized words by how both sound.
//!
//! The recognizer behind a detector is its own business: it gives words with their
//! times, in the order they were said.
mod audio;
mod phonemes;

pub use audio::WakeAudio;
use phonemes::{distance, phonemes};
use roomkit::ChannelError;

/// Fewer sounds than this occur by chance in ordinary speech.
const MIN_PHONEMES: usize = 5;
/// No wake phrase holds a silence this long, in seconds.
const PAUSE: f64 = 0.8;
/// How far back a phrase can begin, in seconds.
pub const WAKE_WINDOW: f64 = 4.0;
const MAX_WORDS: usize = 6;

/// A phrase to listen for, as it was typed, with its sounds.
#[derive(Clone, Debug)]
pub struct WakePhrase {
    text: String,
    phonemes: Vec<char>,
}
impl WakePhrase {
    /// Read a phrase.
    ///
    /// # Errors
    /// The phrase is too short or holds anything but words.
    pub fn parse(text: &str) -> Result<Self, ChannelError> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !text
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, ' ' | '\'' | '’' | '-'))
        {
            return Err(format!("write the wake phrase {text:?} in words only").into());
        }
        let phonemes = phonemes(&text);
        if phonemes.len() < MIN_PHONEMES {
            return Err(format!("the wake phrase {text:?} is too short").into());
        }
        Ok(Self { text, phonemes })
    }

    /// Read every phrase of a detector.
    ///
    /// # Errors
    /// There is no phrase, or one of them cannot be read.
    pub fn parse_all<P: AsRef<str>>(phrases: &[P]) -> Result<Vec<Self>, ChannelError> {
        if phrases.is_empty() {
            return Err("name at least one wake phrase".into());
        }
        phrases.iter().map(|p| Self::parse(p.as_ref())).collect()
    }

    /// The phrase as it was typed, with single spaces.
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// A recognized word. Its times are in seconds on the stream's clock.
#[derive(Clone, Debug, PartialEq)]
pub struct HeardWord {
    /// The word as it was written, punctuation included.
    pub text: String,
    /// When it begins.
    pub start: f64,
    /// When it ends.
    pub end: f64,
}

/// A phrase found among the words heard.
#[derive(Clone, Copy, Debug)]
pub struct WakeMatch<'a> {
    /// The phrase.
    pub phrase: &'a WakePhrase,
    /// The difference in sound, as a fraction of the phrase.
    pub distance: f64,
    /// When the phrase begins, in seconds.
    pub start: f64,
    /// Position of its last word among the words given.
    pub last: usize,
}

/// The closest phrase within `max_distance`. Whole words are compared: "Alexandre"
/// does not contain "Alexa".
pub fn find_wake_phrase<'a>(
    words: &[HeardWord],
    phrases: &'a [WakePhrase],
    max_distance: f64,
) -> Option<WakeMatch<'a>> {
    let mut best: Option<WakeMatch<'_>> = None;
    for (first, word) in words.iter().enumerate() {
        for (length, heard) in runs(words.get(first..)?).into_iter().enumerate() {
            let sounds = phonemes(&heard);
            for phrase in phrases {
                let distance = distance(&phrase.phonemes, &sounds);
                if distance <= max_distance && best.is_none_or(|b| distance < b.distance) {
                    best = Some(WakeMatch {
                        phrase,
                        distance,
                        start: word.start,
                        last: first + length,
                    });
                }
            }
        }
    }
    best
}

/// Growing runs of words from the first one, up to a pause.
fn runs(words: &[HeardWord]) -> Vec<String> {
    let mut runs = Vec::new();
    let mut text = String::new();
    let mut previous: Option<&HeardWord> = None;
    for word in words.iter().take(MAX_WORDS) {
        if previous.is_some_and(|p| word.start - p.end > PAUSE) {
            break;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(word.text.trim());
        runs.push(text.clone());
        previous = Some(word);
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(words: &[(&str, f64, f64)]) -> Vec<HeardWord> {
        words
            .iter()
            .map(|&(text, start, end)| HeardWord {
                text: text.into(),
                start,
                end,
            })
            .collect()
    }

    #[test]
    fn a_phrase_is_checked_when_it_is_read() {
        let error = |phrases: &[&str]| WakePhrase::parse_all(phrases).unwrap_err().to_string();
        assert!(error(&[]).contains("at least one"));
        assert!(error(&["salut"]).contains("too short"));
        assert!(error(&["ok marcel/2"]).contains("words only"));
        assert_eq!(
            WakePhrase::parse(" salut  marcel ").unwrap().text(),
            "salut marcel"
        );
    }

    #[test]
    fn a_phrase_is_found_with_its_start_and_its_last_word() {
        let phrases = WakePhrase::parse_all(&["hey alexa", "salut marcel"]).unwrap();
        let words = heard(&[
            ("Bon,", 0.2, 0.4),
            ("salut", 1.0, 1.3),
            ("Marcelle,", 1.4, 1.9),
            ("ça", 2.0, 2.1),
        ]);
        let found = find_wake_phrase(&words, &phrases, 0.125).unwrap();
        assert_eq!(found.phrase.text(), "salut marcel");
        assert!((found.start - 1.0).abs() < 1e-9);
        assert_eq!(found.last, 2);
    }

    #[test]
    fn whole_words_are_compared() {
        let phrases = WakePhrase::parse_all(&["hey alexa"]).unwrap();
        let words = heard(&[("Et", 0.0, 0.1), ("Alexandre", 0.2, 0.8)]);
        assert!(find_wake_phrase(&words, &phrases, 0.125).is_none());
    }

    #[test]
    fn a_phrase_does_not_span_a_pause() {
        let words = heard(&[("Salut", 1.0, 1.2), ("Marcel", 2.5, 2.9)]);
        assert_eq!(runs(&words), ["Salut"]);
    }
}
