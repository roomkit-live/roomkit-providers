//! Render common Markdown in a spoken reply while the model is still writing it.
use roomkit::voice::TtsStreamFilter;

// Bound lookahead for a possible emphasis span. Ordinary words pass immediately.
const LOOKAHEAD: usize = 512;

/// A streaming filter for emphasis, titles, dividers and soft line breaks.
#[derive(Clone, Default, Debug)]
pub struct SpokenMarkdown {
    pending: String,
    last: Option<char>,
    space: bool,
    breaks: u8,
}

impl TtsStreamFilter for SpokenMarkdown {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn feed(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        self.drain(false)
    }

    fn flush(&mut self) -> String {
        let out = self.drain(true);
        self.reset();
        out
    }

    fn end_segment(&mut self) -> String {
        self.feed(" ")
    }
}

enum Token {
    Wait,
    Literal(usize),
    Skip(usize),
    Pause(usize),
    Span { marker: usize, end: usize },
}

impl SpokenMarkdown {
    fn drain(&mut self, eof: bool) -> String {
        let mut pending = std::mem::take(&mut self.pending);
        let mut out = String::new();
        let mut used = 0;
        while used < pending.len() {
            let (_, text) = pending.split_at(used);
            let step = self.token(text, eof);
            match step {
                Token::Wait => break,
                Token::Skip(n) => used += n,
                Token::Pause(n) => {
                    self.breaks = 2;
                    self.space = true;
                    used += n;
                }
                Token::Literal(n) => {
                    let (literal, _) = text.split_at(n);
                    for ch in literal.chars() {
                        self.write(ch, &mut out);
                    }
                    used += n;
                }
                Token::Span { marker, end } => {
                    let (span, _) = text.split_at(end);
                    let (_, inside) = span.split_at(marker);
                    if text.starts_with('`') {
                        for ch in inside.chars() {
                            self.write(ch, &mut out);
                        }
                    } else {
                        self.pending.push_str(inside);
                        out.push_str(&self.drain(true));
                    }
                    used += end + marker;
                }
            }
        }
        pending.drain(..used);
        self.pending = pending;
        out
    }

    fn token(&self, text: &str, eof: bool) -> Token {
        let Some(first) = text.chars().next() else {
            return Token::Wait;
        };
        let line_start = self.last.is_none() || self.breaks > 0;
        if first.is_ascii_digit() && line_start {
            return numbered_item(text, eof);
        }
        if !matches!(first, '*' | '_' | '`' | '-' | '+' | '#') {
            return Token::Literal(first.len_utf8());
        }
        let count = text.bytes().take_while(|&b| char::from(b) == first).count();
        let (_, tail) = text.split_at(count);
        let final_input = eof || text.len() >= LOOKAHEAD;
        if tail.is_empty() && !final_input {
            return Token::Wait;
        }
        if line_start {
            if matches!(first, '*' | '-' | '_') && count >= 3 {
                let line = tail.trim_start_matches([' ', '\t', '\r']);
                if line.starts_with('\n') || (line.is_empty() && eof) {
                    return Token::Pause(text.len() - line.len());
                }
                if line.is_empty() && !final_input {
                    return Token::Wait;
                }
            }
            if first == '#' && count <= 6 && tail.starts_with(char::is_whitespace) {
                return Token::Skip(count);
            }
            if matches!(first, '-' | '*' | '+') && count == 1 && tail.starts_with([' ', '\t']) {
                return list_marker(tail, count, final_input, count);
            }
        }
        if matches!(first, '*' | '_' | '`')
            && (self.space || self.last.is_none_or(|c| !c.is_alphanumeric()))
            && tail.starts_with(|c: char| !c.is_whitespace())
        {
            return paired_span(text, count, final_input);
        }
        Token::Literal(count)
    }

    fn write(&mut self, ch: char, out: &mut String) {
        if ch.is_whitespace() {
            self.space = true;
            if ch == '\n' {
                self.breaks = self.breaks.saturating_add(1);
            }
            return;
        }
        if self.space
            && let Some(last) = self.last
        {
            if self.breaks >= 2 && (last.is_alphanumeric() || matches!(last, ')' | ']' | '»' | '”'))
            {
                out.push('.');
            }
            out.push(' ');
        }
        self.space = false;
        self.breaks = 0;
        self.last = Some(ch);
        out.push(ch);
    }
}

// Recognize a numbered list at the start of a line. Years and decimal numbers are spoken.
fn numbered_item(text: &str, eof: bool) -> Token {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let (_, tail) = text.split_at(digits);
    if digits <= 3 {
        if tail.is_empty() && !eof {
            return Token::Wait;
        }
        if let Some(rest) = tail.strip_prefix(['.', ')']) {
            return list_marker(rest, digits + 1, eof || text.len() >= LOOKAHEAD, digits);
        }
    }
    Token::Literal(digits)
}

fn list_marker(tail: &str, marker: usize, finished: bool, literal: usize) -> Token {
    let content = tail.trim_start_matches([' ', '\t']);
    if content.is_empty() && !finished {
        return Token::Wait;
    }
    if content.len() < tail.len() && !content.is_empty() && !content.starts_with(['\n', '\r']) {
        return Token::Pause(marker);
    }
    Token::Literal(literal)
}

fn paired_span(text: &str, width: usize, final_input: bool) -> Token {
    let (marker, tail) = text.split_at(width);
    let boundary = tail
        .find("\n\n")
        .into_iter()
        .chain(tail.find("\r\n\r\n"))
        .min();
    for (i, _) in tail.match_indices(marker) {
        if width + i + width >= LOOKAHEAD || boundary.is_some_and(|end| i >= end) {
            break;
        }
        let (before, closing) = tail.split_at(i);
        let (_, after) = closing.split_at(width);
        if before.is_empty() || before.ends_with(char::is_whitespace) {
            continue;
        }
        if after.is_empty() && !final_input {
            return Token::Wait;
        }
        if !after.starts_with(|c: char| c.is_alphanumeric() || marker.starts_with(c)) {
            return Token::Span {
                marker: width,
                end: width + i,
            };
        }
    }
    if final_input || boundary.is_some() {
        Token::Literal(width)
    } else {
        Token::Wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_streamed_poem_keeps_its_title_and_verse_without_speaking_the_layout() {
        let poem = "Of course:\n\n---\n\n**The Wind and the Dream**\n\nThe wind stirs the leaves,\na secret only dawn can read.\n\n*Listen* to the breeze.";
        let spoken = "Of course: The Wind and the Dream. The wind stirs the leaves, a secret only dawn can read. Listen to the breeze.";
        let mut f = SpokenMarkdown::default();
        let mut out = String::new();
        for ch in poem.chars() {
            out.push_str(&f.feed(&ch.to_string()));
        }
        out.push_str(&f.flush());
        assert_eq!(out, spoken);
        assert_eq!(f.apply(poem), spoken);
    }

    #[test]
    fn list_items_get_a_spoken_boundary_even_when_the_marker_is_split() {
        let mut f = SpokenMarkdown::default();
        let source =
            "Places:\n1. Ontario (the largest)\n2) Alberta\n- Manitoba\n\n3.14 is a number.";
        let expected = "Places: Ontario (the largest). Alberta. Manitoba. 3.14 is a number.";
        let mut out = String::new();
        for c in source.chars() {
            out.push_str(&f.feed(&c.to_string()));
        }
        out.push_str(&f.flush());
        assert_eq!(out, expected);
        assert_eq!(f.apply(source), expected);
        assert_eq!(f.apply("Sign:\n+  \nDone."), "Sign: + Done.");
        assert_eq!(f.apply("+ one\n+ two\n+4"), "one. two +4");
        assert_eq!(f.apply("1608. A year."), "1608. A year.");
        assert_eq!(f.apply("42.\n\nThe answer."), "42. The answer.");
        let mut answer = f.feed("42.");
        answer.push_str(&f.feed("  \nIt is."));
        answer.push_str(&f.flush());
        assert_eq!(answer, "42. It is.");
    }

    #[test]
    fn ordinary_words_are_immediate_and_literal_symbols_survive() {
        let mut f = SpokenMarkdown::default();
        assert_eq!(f.feed("Hello!"), "Hello!");
        assert_eq!(f.feed("\n\n---\n"), "");
        assert_eq!(f.flush(), "");
        let text = "2 * 3, -2, well-known, file_name and C#.";
        assert_eq!(f.apply(text), text);
        assert_eq!(f.apply("## A title\r\n\r\nA `word`."), "A title. A word.");
        assert_eq!(f.apply("---\n\n"), "");
        assert_eq!(
            f.apply("- first item\n* second item"),
            "first item. second item"
        );
        assert_eq!(f.apply("**The _wind_ blows**"), "The wind blows");
        for literal in ["Files *.wav", "Some *unfinished", "--- words", "2*3"] {
            assert_eq!(f.apply(literal), literal);
        }
        let mut math = f.feed("2*");
        math.push_str(&f.end_segment());
        math.push_str(&f.feed("3"));
        math.push_str(&f.flush());
        assert_eq!(math, "2* 3");
        let long = format!("*{}*.", "a".repeat(LOOKAHEAD - 1));
        let expected = f.apply(&long);
        assert_eq!(expected, long);
        let (head, tail) = long.split_at(LOOKAHEAD);
        let mut streamed = f.feed(head);
        streamed.push_str(&f.feed(tail));
        streamed.push_str(&f.flush());
        assert_eq!(streamed, expected);
        let paragraphs = "*One\n\nTwo*.";
        let whole = f.apply(paragraphs);
        assert_eq!(whole, "*One. Two*.");
        let mut split = f.feed("*One\n\n");
        split.push_str(&f.feed("Two*."));
        split.push_str(&f.flush());
        assert_eq!(split, whole);
        assert_eq!(f.feed("*before"), "");
        assert_eq!(f.end_segment(), "");
        assert_eq!(f.feed("after*."), "before after.");
    }
}
