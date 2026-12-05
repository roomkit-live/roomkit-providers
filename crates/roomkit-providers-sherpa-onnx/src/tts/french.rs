use num2words::{Lang, Num2Words};

/// Expand French cardinals, decimal digits and clock times before phonemization.
/// Preserve significant leading zeroes in codes and fractional parts.
pub fn spoken_numbers(mut text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    while let Some(start) = text.find(|c: char| c.is_ascii_digit()) {
        let (prefix, number) = text.split_at(start);
        if !output.is_empty() && matches!(prefix.trim(), "-" | "–" | "—") {
            output.push_str(" à ");
        } else if let Some((prefix, word)) = sign(prefix) {
            output.push_str(prefix);
            output.push_str(word);
        } else {
            output.push_str(prefix);
        }
        let (whole, rest) = digits(number);
        output.push_str(&integer(whole));
        text = rest;
        if let Some(tail) = rest.trim_start_matches(' ').strip_prefix(['h', 'H'])
            && tail.chars().next().is_none_or(|c| !c.is_alphabetic())
        {
            output.push_str(if whole == "1" { " heure " } else { " heures " });
            text = tail.trim_start_matches(' ');
        } else if let Some(fraction) = rest.strip_prefix([',', '.'])
            && fraction.starts_with(|c: char| c.is_ascii_digit())
        {
            let (fraction, tail) = digits(fraction);
            output.push_str(" virgule ");
            output.push_str(&digit_names(fraction));
            text = tail;
        }
        if text.starts_with(|c: char| c.is_alphabetic()) {
            output.push(' ');
        }
    }
    output.push_str(text);
    output
}
fn sign(prefix: &str) -> Option<(&str, &'static str)> {
    let sign = prefix.chars().next_back()?;
    let rest = prefix.strip_suffix(sign)?;
    if rest.ends_with(|c: char| c.is_alphanumeric()) {
        return None;
    }
    match sign {
        '-' | '−' => Some((rest, "moins ")),
        '+' => Some((rest, "plus ")),
        _ => None,
    }
}
fn digits(s: &str) -> (&str, &str) {
    s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()))
}
fn integer(s: &str) -> String {
    if s.len() <= 9
        && (s.len() == 1 || !s.starts_with('0'))
        && let Ok(value) = s.parse::<u32>()
        && let Ok(words) = Num2Words::new(value).lang(Lang::French).to_words()
    {
        return words;
    }
    digit_names(s)
}
fn digit_names(s: &str) -> String {
    const NAMES: [&str; 10] = [
        "zéro", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf",
    ];
    s.bytes()
        .filter_map(|c| NAMES.get(usize::from(c - b'0')).copied())
        .collect::<Vec<_>>()
        .join(" ")
}
#[cfg(test)]
mod tests {
    #[test]
    fn says_codes_times_and_fractional_zeroes() {
        assert_eq!(
            super::spoken_numbers("Il faut 3-4 minutes."),
            "Il faut trois à quatre minutes."
        );
        assert_eq!(
            super::spoken_numbers("De −4 à +4 degrés."),
            "De moins quatre à plus quatre degrés."
        );
        assert_eq!(
            super::spoken_numbers("À 14 h 30, code 0042, total 2,05."),
            "À quatorze heures trente, code zéro zéro quatre deux, total deux virgule zéro cinq."
        );
    }
}
