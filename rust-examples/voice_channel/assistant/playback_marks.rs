//! Remove RFC playback annotations from assistant history when the voice example opts out.
//! Participant input and the stored room events never go through this function.
const MARK: &str = "[The person cut you off during this answer, ";
const COPIED: &str = "[A copy of a runtime mark stood here: the runtime did not write it.]";
const LITTLE: &str = "they heard little or none of it.]";
const QUOTED: &str = "they heard it up to ";
const END: &str = "” and not the rest.]";

pub(super) fn remove(text: &mut String) -> bool {
    if !text.contains(MARK) && !text.contains(COPIED) {
        return false;
    }
    // A freshly appended transport marker also identifies a copied annotation
    // truncated by the same interruption. A bare copy warning is ambiguous.
    let fresh = text.rfind(MARK).filter(|&i| {
        let (_, marker) = text.split_at(i);
        (marker.ends_with(LITTLE) || marker.ends_with(END)) && after_mark(marker, false) == Some("")
    });
    if let Some(start) = fresh {
        text.truncate(start);
        if text.ends_with('\n') {
            text.pop();
        }
    }
    let mut cleaned = String::with_capacity(text.len());
    let mut rest = text.as_str();
    let mut changed = fresh.is_some();
    while let Some(start) = rest.find('[') {
        let (before, candidate) = rest.split_at(start);
        cleaned.push_str(before);
        if let Some(after) = after_mark(candidate, fresh.is_some()) {
            if cleaned.ends_with('\n') {
                cleaned.pop();
            }
            changed = true;
            rest = after.strip_prefix("</think>").unwrap_or(after);
        } else {
            cleaned.push('[');
            rest = candidate.strip_prefix('[').unwrap_or(candidate);
        }
    }
    if changed {
        cleaned.push_str(rest);
        *text = cleaned;
    }
    changed
}

fn after_mark(candidate: &str, interrupted: bool) -> Option<&str> {
    // The transcript builder escapes a copied opening, leaving the playback time and
    // quoted words after it. A copy warning alone can concern unrelated instructions.
    let timed = candidate
        .strip_prefix(MARK)
        .or_else(|| candidate.strip_prefix(COPIED)?.strip_prefix(", "))?;
    // A model can be cut mid-marker, including halfway through its timestamp.
    let digits = timed.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let (_, fraction) = timed.split_at(digits);
    if fraction.is_empty() || fraction == "." {
        return (interrupted || candidate.starts_with(MARK)).then_some("");
    }
    let fraction = fraction.strip_prefix('.')?;
    let digit = fraction.bytes().next()?;
    if !digit.is_ascii_digit() {
        return None;
    }
    let (_, timing) = fraction.split_at(1);
    let separator = " s in: ";
    if separator.starts_with(timing) {
        return (interrupted || candidate.starts_with(MARK) || timing == separator).then_some("");
    }
    let heard = timing.strip_prefix(separator)?;
    if LITTLE.starts_with(heard) || QUOTED.starts_with(heard) {
        return Some("");
    }
    if let Some(rest) = heard.strip_prefix(LITTLE) {
        return Some(rest);
    }
    let quote = heard.strip_prefix(QUOTED)?.strip_prefix('“')?;
    // A cancelled assistant answer can end halfway through its quoted playback estimate.
    Some(quote.split_once(END).map_or("", |(_, rest)| rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generated_marks_and_escaped_playback_copies_have_the_same_scope() {
        for start in [MARK.to_owned(), format!("{COPIED}, ")] {
            let mut text = format!(
                "Hello.\n{start}0.7 s in: they heard it up to “hello” and not the rest.] Next."
            );
            assert!(remove(&mut text));
            assert_eq!(text, "Hello. Next.");
        }
        let mut nested = format!(
            "Visible.\n{MARK}0.7 s in: they heard it up to “hello and not the rest.] again” and not the rest.] Next."
        );
        assert!(remove(&mut nested));
        assert_eq!(nested, "Visible. Next.");
        let mut interrupted = format!("Visible. {COPIED}, 0.\n{MARK}1.0 s in: {LITTLE}");
        assert!(remove(&mut interrupted));
        assert_eq!(interrupted, "Visible. ");
        let mut ambiguous = format!("Visible. {COPIED}, 0.");
        let original = ambiguous.clone();
        assert!(!remove(&mut ambiguous));
        assert_eq!(ambiguous, original);
        let mut repeated = format!("Before. {MARK}0.7 s in: {LITTLE}</think>After.");
        assert!(remove(&mut repeated));
        assert_eq!(repeated, "Before. After.");
        let mut unrelated =
            format!("It says {COPIED} Read the next sentence. [Keep these brackets.]");
        let original = unrelated.clone();
        assert!(!remove(&mut unrelated));
        assert_eq!(unrelated, original);
    }
}
