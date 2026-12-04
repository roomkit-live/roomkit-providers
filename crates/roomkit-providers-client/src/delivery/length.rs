//! What a vendor takes of a message's text, Python's
//! `roomkit.core._max_length._cut` and `roomkit.providers.sms._length`
//! (RMK-2396): a text cut by RFC §6.6's rule, to a number of characters
//! ([`cut`]) or, for an SMS, to what the encoding the vendor sends it in
//! takes ([`sms_cut`]).
//!
//! A vendor counts an SMS in septets for a text all in the GSM 7-bit
//! default alphabet (3GPP TS 23.038), a character of the alphabet's
//! extension table taking two (the escape, then the character); in UTF-16
//! code units for any other, which it sends in UCS-2, a character past the
//! Basic Multilingual Plane (an emoji) taking two.

/// What ends a cut text (RFC §6.6): three ASCII dots, which are in the GSM
/// 7-bit alphabet, as `U+2026` is not.
const CUT_MARKER: &str = "...";

/// The GSM 7-bit default alphabet, but its escape to the extension table.
const GSM7_BASIC: &str = concat!(
    "@£$¥èéùìòÇ\nØø\rÅå",
    "Δ_ΦΓΛΩΠΨΣΘΞÆæßÉ",
    " !\"#¤%&'()*+,-./0123456789:;<=>?",
    "¡ABCDEFGHIJKLMNOPQRSTUVWXYZÄÖÑÜ§",
    "¿abcdefghijklmnopqrstuvwxyzäöñüà",
);

/// The characters of the GSM 7-bit extension table: two septets each.
const GSM7_EXTENSION: &str = "\u{c}^{}\\[~]|€";

/// `text` cut to `limit` characters (Unicode scalar values, as Python
/// counts a `str`), never inside one: it ends with `...` within the limit,
/// but below four characters, where it has no marker. The same text when
/// it fits.
#[must_use]
pub fn cut(text: &str, limit: usize) -> String {
    cut_counted(text, limit, |_| 1)
}

/// `text` cut by RFC §6.6's rule to what a vendor takes of one SMS, in
/// the encoding of the text it is sent: `gsm7` septets for a text all in
/// the GSM 7-bit alphabet, else `ucs2` UTF-16 code units. A cut to `ucs2`
/// that keeps only GSM-7 characters is sent in septets, so the text is cut
/// to `gsm7` instead, before its first character outside GSM-7. The cut
/// ends with `...`, three septets or three units, and never splits a
/// character. The same text when it fits.
#[must_use]
pub fn sms_cut(text: &str, gsm7: usize, ucs2: usize) -> String {
    if text.chars().all(in_gsm7) {
        return cut_counted(text, gsm7, septets);
    }
    let in_ucs2 = cut_counted(text, ucs2, char::len_utf16);
    if in_ucs2 == text || !in_ucs2.chars().all(in_gsm7) {
        return in_ucs2;
    }
    let before: String = text
        .chars()
        .take_while(|&character| in_gsm7(character))
        .collect();
    let marker = marker_for(gsm7);
    let kept = fitting(&before, gsm7 - marker.len(), septets);
    format!("{kept}{marker}")
}

fn in_gsm7(character: char) -> bool {
    GSM7_BASIC.contains(character) || GSM7_EXTENSION.contains(character)
}

fn septets(character: char) -> usize {
    if GSM7_EXTENSION.contains(character) {
        2
    } else {
        1
    }
}

/// `text` cut to `limit` as `size` counts each character, as [`cut`] cuts
/// characters: with the marker within the limit, without it below four.
fn cut_counted(text: &str, limit: usize, size: impl Fn(char) -> usize) -> String {
    if text.chars().map(&size).sum::<usize>() <= limit {
        return text.to_owned();
    }
    let marker = marker_for(limit);
    let kept = fitting(text, limit - marker.len(), size);
    format!("{kept}{marker}")
}

/// What ends a text cut to `limit`: no marker below four.
fn marker_for(limit: usize) -> &'static str {
    if limit > CUT_MARKER.len() {
        CUT_MARKER
    } else {
        ""
    }
}

/// The longest start of `text` that fits in `room` as `size` counts each
/// character.
fn fitting(text: &str, room: usize, size: impl Fn(char) -> usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|&character| {
            used += size(character);
            used <= room
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The alphabet holds the 127 characters of the default table, the
    /// escape apart, and the extension table its ten.
    #[test]
    fn the_tables_are_3gpp_s() {
        assert_eq!(GSM7_BASIC.chars().count(), 127);
        assert_eq!(GSM7_EXTENSION.chars().count(), 10);
        assert!(!GSM7_BASIC.contains('\u{1b}'));
    }

    /// Python's `sms_cut`: a cut to the UTF-16 limit that keeps GSM-7
    /// alone goes out in septets, so the text is cut to the septets' limit
    /// before its first character outside GSM-7; one that keeps an emoji
    /// stays in UTF-16 units.
    #[test]
    fn a_cut_that_keeps_gsm7_alone_is_counted_in_septets() {
        let before_e = format!("{}ê", "a".repeat(1000));
        assert_eq!(
            sms_cut(&before_e, 1600, 700),
            format!("{}...", "a".repeat(1000))
        );
        let past_septets = format!("{}ê", "a".repeat(2000));
        assert_eq!(
            sms_cut(&past_septets, 1600, 700),
            format!("{}...", "a".repeat(1597))
        );
        let emoji = format!("😀{}", "a".repeat(699));
        assert_eq!(
            sms_cut(&emoji, 1600, 700),
            format!("😀{}...", "a".repeat(695))
        );
        let fits = format!("{}ê", "a".repeat(699));
        assert_eq!(sms_cut(&fits, 1600, 700), fits);
    }

    /// Python's `_cut` below four characters: no marker.
    #[test]
    fn a_cut_below_four_characters_has_no_marker() {
        assert_eq!(cut("abcde", 3), "abc");
        assert_eq!(cut("abcde", 4), "a...");
        assert_eq!(cut("abc", 3), "abc");
    }
}
