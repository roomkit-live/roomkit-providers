//! Compare a typed phrase with recognized text by how both sound in French.
use piper_plus_g2p::french::phonemize_french;

const VOWELS: &str = "aɑeɛəiouyøœɔ\u{e056}\u{e057}\u{e058}";
const CLOSE_VOWELS: [&str; 11] = [
    "eɛ", "ɛə", "əø", "øœ", "œə", "oɔ", "aɑ", "eə", "iy", "uy", "ɛa",
];
const CLOSE_CONSONANTS: [&str; 11] = [
    "pb", "td", "kɡ", "fv", "sz", "ʃʒ", "mn", "ij", "uw", "ɥy", "vb",
];
/// The G2P's private code point for the vowel of "lune".
const PRIVATE_Y: char = '\u{e01e}';

/// Greetings the G2P reads letter by letter or mutes, as typed and as Kroko writes them.
fn greeting(word: &str) -> &str {
    match word {
        "hey" | "hé" | "eh" | "et" | "est" | "hei" => "é",
        "ok" | "okay" | "oké" | "okey" => "oké",
        other => other,
    }
}

pub(super) fn phonemes(text: &str) -> Vec<char> {
    let text = text.to_lowercase();
    let words: Vec<_> = text
        .split(|c: char| c.is_whitespace() || ".,!?;:\"«»".contains(c))
        .filter(|word| !word.is_empty())
        .map(greeting)
        .collect();
    phonemize_french(&words.join(" "))
        .iter()
        .flat_map(|phoneme| phoneme.chars())
        .filter(|c| !" ˈˌː.,!?;:-'’".contains(*c))
        .map(|c| if c == PRIVATE_Y { 'y' } else { c })
        .collect()
}

fn substitution(a: char, b: char) -> f64 {
    let close = |pairs: &[&str]| pairs.iter().any(|p| p.contains(a) && p.contains(b));
    if a == b {
        0.0
    } else if VOWELS.contains(a) && VOWELS.contains(b) {
        if close(&CLOSE_VOWELS) { 0.25 } else { 0.6 }
    } else if close(&CLOSE_CONSONANTS) {
        0.5
    } else {
        1.0
    }
}

/// Edit cost between the phrase and all of the words heard, per phoneme of the phrase.
pub(super) fn distance(phrase: &[char], heard: &[char]) -> f64 {
    const EXTRA: f64 = 0.7;
    const MISSING: f64 = 1.0;
    let mut row = vec![0.0];
    row.extend(heard.iter().scan(0.0, |cost, _| {
        *cost += EXTRA;
        Some(*cost)
    }));
    let mut length = 0.0_f64;
    for &wanted in phrase {
        length += 1.0;
        let mut left = length * MISSING;
        let mut next = vec![left];
        for (pair, &got) in row.windows(2).zip(heard) {
            let [diagonal, above] = pair else { continue };
            left = (diagonal + substitution(wanted, got))
                .min(above + MISSING)
                .min(left + EXTRA);
            next.push(left);
        }
        row = next;
    }
    row.last().copied().unwrap_or_default() / length.max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn apart(phrase: &str, heard: &str) -> f64 {
        distance(&phonemes(phrase), &phonemes(heard))
    }

    #[test]
    fn the_spellings_of_one_pronunciation_match() {
        for (phrase, heard) in [
            ("hey alexa", "Et Alexa,"),
            ("ok luge", "Okay, luge."),
            ("dis siri", "Dit Syrie"),
            ("salut marcel", "Salut Marcelle !"),
        ] {
            assert!(apart(phrase, heard) < 0.01, "{phrase} / {heard}");
        }
    }

    #[test]
    fn near_phrases_stay_apart() {
        for (phrase, heard) in [
            ("salut marcel", "Salut Martial"),
            ("salut marcel", "Et Marcel"),
            ("salut marcel", "Marcel"),
            ("hey alexa", "Salut Alexa"),
            ("hey alexa", "Et Alexandre"),
            ("ok luge", "Ok, Lucie"),
        ] {
            assert!(apart(phrase, heard) > 0.125, "{phrase} / {heard}");
        }
    }

    #[test]
    fn silence_is_as_far_as_the_whole_phrase() {
        assert!((distance(&phonemes("salut marcel"), &[]) - 1.0).abs() < 1e-9);
    }
}
