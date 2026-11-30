//! telegramify-markdown's LaTeX to Unicode conversion
//! (`latex_escape/helper.py`, MIT, Copyright (c) 2024 Jasmine), ported: a
//! recursive descent over the formula's characters that writes each command
//! it knows as the Unicode its tables give (`tables.rs`), sub- and
//! superscripts, fractions, roots, styles and environments as readable
//! text, and any other command as written.
//!
//! The formula is read by character, as Python indexes a `str`, and its
//! characters are judged by Python's `str` methods (`super::python`).
//!
//! One difference is named: Python gives a formula up, keeping it as
//! written, where its recursion limit stops the descent (a few hundred
//! nested groups, as many as the frames its caller left); this port gives
//! it up past [`DEEPEST`] nested descents.

#![expect(
    clippy::indexing_slicing,
    clippy::string_slice,
    reason = "a port of Python's index arithmetic over a formula's characters: each index is \
              bounded by the loop or the search that makes it, as Python's"
)]

mod tables;

use super::python::{is_alnum, is_decimal, is_digit, is_space, lstrip, strip};

/// Where a combining command puts its mark: after the first character
/// (and the spaces and marks that follow it), after the last, or after
/// each.
#[derive(Clone, Copy)]
pub(super) enum Combining {
    First,
    Last,
    Every,
}

/// The deepest the descent goes: past it the formula is kept as written,
/// as Python's recursion limit keeps it.
const DEEPEST: usize = 300;

/// The descent went past [`DEEPEST`].
struct TooDeep;

type Read<T> = Result<T, TooDeep>;

/// The Unicode `latex` reads as: Python's `LatexToUnicodeHelper.convert`.
pub(crate) fn convert(latex: &str) -> String {
    let chars: Vec<char> = latex.chars().collect();
    let mut parser = Parser { depth: 0 };
    parser
        .parse(&chars)
        .unwrap_or_else(|TooDeep| latex.to_owned())
}

/// Whether `latex` holds any of the commands the conversion knows, as
/// Python's `_contains_latex_symbols` asks: a text of five characters or
/// more holding `\frac`, `\sqrt`, `\begin`, or a key of the symbols, the
/// negations or the styles.
pub(crate) fn contains_symbols(latex: &str) -> bool {
    if latex.chars().count() < 5 {
        return false;
    }
    let probes = ["\\frac", "\\sqrt", "\\begin"].into_iter();
    let probes = probes
        .chain(tables::SYMBOLS.iter().map(|&(key, _)| key))
        .chain(tables::NOT_MAP.iter().map(|&(key, _)| key))
        .chain(tables::STYLES.iter().map(|&(key, _)| key));
    probes.into_iter().any(|probe| latex.contains(probe))
}

fn lookup<K: Ord + ?Sized, V: Copy>(table: &[(&K, V)], key: &K) -> Option<V> {
    let found = table.binary_search_by(|(k, _)| (*k).cmp(key));
    found.ok().and_then(|at| table.get(at)).map(|entry| entry.1)
}

fn symbol(command: &str) -> Option<&'static str> {
    lookup(tables::SYMBOLS, command)
}

fn char_lookup(table: &[(char, &'static str)], c: char) -> Option<&'static str> {
    let found = table.binary_search_by(|(k, _)| k.cmp(&c));
    found.ok().map(|at| table[at].1)
}

fn combining(command: &str) -> Option<(char, Combining)> {
    let found = tables::COMBINING.binary_search_by(|(k, _, _)| (*k).cmp(command));
    found.ok().map(|at| {
        let (_, mark, kind) = tables::COMBINING[at];
        (mark, kind)
    })
}

fn style(command: &str) -> Option<&'static [(char, &'static str)]> {
    let found = tables::STYLES.binary_search_by(|(k, _)| (*k).cmp(command));
    found.ok().map(|at| tables::STYLES[at].1)
}

fn fraction(numerator: &str, denominator: &str) -> Option<&'static str> {
    let key = (numerator, denominator);
    let found = tables::FRACTIONS.binary_search_by(|(k, _)| (*k).cmp(&key));
    found.ok().map(|at| tables::FRACTIONS[at].1)
}

/// Python's `is_combining_char`.
fn is_combining(c: char) -> bool {
    matches!(c,
        '\u{300}'..='\u{36f}'
        | '\u{1ab0}'..='\u{1aff}'
        | '\u{1dc0}'..='\u{1dff}'
        | '\u{20d0}'..='\u{20ff}'
        | '\u{fe20}'..='\u{fe2f}')
}

/// Python's `translate_combining(command, text)`.
fn translate_combining(command: &str, text: &str) -> String {
    let Some((mark, kind)) = combining(command) else {
        return text.to_owned();
    };
    let chars: Vec<char> = text.chars().collect();
    match kind {
        Combining::First => {
            let mut at = 1;
            while at < chars.len() && (is_space(chars[at]) || is_combining(chars[at])) {
                at += 1;
            }
            let at = at.min(chars.len());
            let mut out: String = chars[..at].iter().collect();
            out.push(mark);
            out.extend(&chars[at..]);
            out
        }
        Combining::Last => {
            let mut out = text.to_owned();
            out.push(mark);
            out
        }
        Combining::Every => chars.iter().flat_map(|&c| [c, mark]).collect(),
    }
}

/// Python's `make_not(negated)`.
fn make_not(negated: &str) -> String {
    let trimmed = strip(negated);
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return " ".to_owned();
    };
    if let Some(own) = lookup(tables::NOT_MAP, trimmed) {
        return own.to_owned();
    }
    format!("{first}\u{338}{}", chars.as_str())
}

/// Python's `try_make_subscript` and `try_make_superscript`: the text in
/// the table's characters, `None` where one has none.
fn try_make(table: &[(char, &'static str)], text: &str) -> Option<String> {
    text.chars().map(|c| char_lookup(table, c)).collect()
}

/// Python's `make_subscript` and `make_superscript`, `mark` their `_` or
/// `^`.
fn make_script(table: &[(char, &'static str)], mark: char, text: &str) -> String {
    let text = strip(text);
    if text.is_empty() {
        return String::new();
    }
    if let Some(script) = try_make(table, text) {
        return script;
    }
    if text.chars().count() == 1 {
        return format!("{mark}{text}");
    }
    format!("{mark}({text})")
}

fn make_subscript(text: &str) -> String {
    make_script(tables::SUBSCRIPTS, '_', text)
}

fn make_superscript(text: &str) -> String {
    make_script(tables::SUPERSCRIPTS, '^', text)
}

/// Python's `make_sqrt(index, radicand)`.
fn make_sqrt(index: &str, radicand: &str) -> String {
    let radix = match index {
        "" | "2" => "\u{221a}".to_owned(),
        "3" => "\u{221b}".to_owned(),
        "4" => "\u{221c}".to_owned(),
        _ => {
            let raised = try_make(tables::SUPERSCRIPTS, index).filter(|s| !s.is_empty());
            raised.unwrap_or_else(|| format!("({index})")) + "\u{221a}"
        }
    };
    radix + &translate_combining("\\overline", radicand)
}

/// Python's `maybe_parenthesize(text)`.
fn maybe_parenthesize(text: &str) -> String {
    let needs = |c: char| !(is_alnum(c) || is_combining(c) || is_decimal(c) || c == '_');
    if text.chars().any(needs) {
        format!("({text})")
    } else {
        text.to_owned()
    }
}

/// Python's `make_fraction(numerator, denominator)`.
fn make_fraction(numerator: &str, denominator: &str) -> String {
    let (n, d) = (strip(numerator), strip(denominator));
    if n.is_empty() && d.is_empty() {
        return String::new();
    }
    if let Some(own) = fraction(n, d) {
        return own.to_owned();
    }
    format!("{}/{}", maybe_parenthesize(n), maybe_parenthesize(d))
}

/// `chars[from..to]` as Python slices it: empty where `to` is before
/// `from`, and clipped to the end.
fn slice(chars: &[char], from: usize, to: usize) -> &[char] {
    let to = to.min(chars.len());
    let from = from.min(to);
    &chars[from..to]
}

fn text_of(chars: &[char]) -> String {
    chars.iter().collect()
}

/// Python's `parse_command(latex, start)`: `\` then ASCII letters, or `\`
/// then any one character but a line break (`\\([a-zA-Z]+|.)`); a lone
/// `\` where nothing matches.
fn parse_command(latex: &[char], start: usize) -> (String, usize) {
    match latex.get(start + 1) {
        Some(c) if c.is_ascii_alphabetic() => {
            let letters = latex[start + 1..]
                .iter()
                .take_while(|c| c.is_ascii_alphabetic())
                .count();
            (
                text_of(&latex[start..=start + letters]),
                start + 1 + letters,
            )
        }
        Some(&c) if c != '\n' => (format!("\\{c}"), start + 2),
        _ => ("\\".to_owned(), start + 1),
    }
}

/// Python's `parse_spaces(latex, start)`.
fn parse_spaces(latex: &[char], start: usize) -> (&'static str, usize) {
    let run = latex[start..].iter().take_while(|&&c| is_space(c)).count();
    let end = start + run;
    let spaces = if latex[start..end].contains(&'\n') {
        "\n\n"
    } else {
        " "
    };
    (spaces, end)
}

/// Python's `_parse_delimiter(latex, index)`.
fn parse_delimiter(latex: &[char], index: usize) -> (String, usize) {
    let Some(&c) = latex.get(index) else {
        return (String::new(), index);
    };
    match c {
        '\\' => {
            let (command, next) = parse_command(latex, index);
            if command == "\\" {
                return ("\\".to_owned(), index + 1);
            }
            let shown = symbol(&command).map_or_else(
                || command.trim_start_matches('\\').to_owned(),
                str::to_owned,
            );
            (shown, next)
        }
        '.' => (String::new(), index + 1),
        other => (other.to_string(), index + 1),
    }
}

/// Python's `_parse_env_name(latex, index)`.
fn parse_env_name(latex: &[char], index: usize) -> (String, usize) {
    if latex.get(index) == Some(&'{')
        && let Some(close) = latex[index..].iter().position(|&c| c == '}')
    {
        let close = index + close;
        return (text_of(&latex[index + 1..close]), close + 1);
    }
    (String::new(), index)
}

/// Where `needle` first starts in `haystack` from `from` on.
fn find(haystack: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from);
    }
    let rest = haystack.get(from..)?;
    rest.windows(needle.len())
        .position(|w| w == needle)
        .map(|at| from + at)
}

/// Python's `_parse_environment(latex, index, env_name)`: its raw content
/// up to `\end{name}`, or to the end where none closes it.
fn parse_environment<'a>(latex: &'a [char], index: usize, name: &str) -> (&'a [char], usize) {
    let marker: Vec<char> = format!("\\end{{{name}}}").chars().collect();
    match find(latex, &marker, index) {
        None => (slice(latex, index, latex.len()), latex.len()),
        Some(end) => (&latex[index..end], end + marker.len()),
    }
}

/// The rows of an environment's content: split on `\\`, each stripped,
/// the empty ones left out.
fn rows_of(content: &str) -> Vec<&str> {
    content
        .split("\\\\")
        .map(strip)
        .filter(|row| !row.is_empty())
        .collect()
}

struct Parser {
    depth: usize,
}

impl Parser {
    /// Python's `parse(latex)`.
    fn parse(&mut self, latex: &[char]) -> Read<String> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err(TooDeep);
        }
        let parsed = self.parse_within(latex);
        self.depth -= 1;
        parsed
    }

    fn parse_str(&mut self, latex: &str) -> Read<String> {
        let chars: Vec<char> = latex.chars().collect();
        self.parse(&chars)
    }

    fn parse_within(&mut self, latex: &[char]) -> Read<String> {
        let mut result: Vec<String> = Vec::new();
        let mut i = 0;
        while i < latex.len() {
            let c = latex[i];
            if c == '\\' {
                let (command, next) = parse_command(latex, i);
                space_a_mixed_fraction(&command, &mut result);
                let (handled, next) = self.handle_command(&command, latex, next)?;
                result.push(handled);
                i = next;
            } else if c == '{' {
                let (block, next) = self.parse_block(latex, i)?;
                result.push(block);
                i = next;
            } else if c == '_' || c == '^' {
                let (script, next) = self.script(c, latex, i + 1, &mut result)?;
                result.push(script);
                i = next;
            } else if is_space(c) {
                let (spaces, next) = parse_spaces(latex, i);
                result.push(spaces.to_owned());
                i = next;
            } else {
                result.push(c.to_string());
                i += 1;
            }
        }
        Ok(result.concat())
    }

    /// The sub- or superscript (`mark` `_` or `^`) whose argument starts
    /// at `i`.
    fn script(
        &mut self,
        mark: char,
        latex: &[char],
        i: usize,
        result: &mut [String],
    ) -> Read<(String, usize)> {
        let (arg, next) = match latex.get(i) {
            Some('{') => self.parse_block(latex, i)?,
            Some('\\') => {
                let (command, next) = parse_command(latex, i);
                space_a_mixed_fraction(&command, result);
                self.handle_command(&command, latex, next)?
            }
            Some(&c) => (c.to_string(), i + 1),
            None => (String::new(), i),
        };
        let script = if mark == '_' {
            make_subscript(&arg)
        } else {
            make_superscript(&arg)
        };
        Ok((script, next))
    }

    /// Python's `parse_block(latex, start)`: a `{...}` group, parsed; else
    /// one token, a command handled or a character as it is.
    fn parse_block(&mut self, latex: &[char], start: usize) -> Read<(String, usize)> {
        let Some(&c) = latex.get(start) else {
            return Ok((String::new(), start));
        };
        if c != '{' {
            if c == '\\' {
                let (command, next) = parse_command(latex, start);
                return self.handle_command(&command, latex, next);
            }
            return Ok((c.to_string(), start + 1));
        }
        let end = closing(latex, start, '{', '}');
        let inner = slice(latex, start + 1, end.saturating_sub(1));
        Ok((self.parse(inner)?, end))
    }

    /// Python's `parse_optional(latex, start)`: a `[...]` group, parsed;
    /// an empty text where none opens.
    fn parse_optional(&mut self, latex: &[char], start: usize) -> Read<(String, usize)> {
        if latex.get(start) != Some(&'[') {
            return Ok((String::new(), start));
        }
        let end = closing(latex, start, '[', ']');
        let inner = slice(latex, start + 1, end.saturating_sub(1));
        Ok((self.parse(inner)?, end))
    }

    /// One block's argument, then another's.
    fn two_blocks(&mut self, latex: &[char], index: usize) -> Read<(String, String, usize)> {
        let (first, index) = self.parse_block(latex, index)?;
        let (second, index) = self.parse_block(latex, index)?;
        Ok((first, second, index))
    }

    /// Python's `handle_command(command, latex, index)`, its cases in its
    /// order.
    fn handle_command(
        &mut self,
        command: &str,
        latex: &[char],
        index: usize,
    ) -> Read<(String, usize)> {
        if let Some(shown) = symbol(command) {
            return Ok((shown.to_owned(), index));
        }
        if command == "\\not" {
            return Ok(negated(latex, index));
        }
        if combining(command).is_some() {
            let (arg, index) = self.parse_block(latex, index)?;
            return Ok((translate_combining(command, &arg), index));
        }
        if let Some(handled) = self.handle_argued(command, latex, index)? {
            return Ok(handled);
        }
        match command {
            "\\begin" => {
                let (name, index) = parse_env_name(latex, index);
                let (content, index) = parse_environment(latex, index, &name);
                let content = text_of(content);
                Ok((self.render_environment(&name, &content)?, index))
            }
            "\\end" => Ok((String::new(), parse_env_name(latex, index).1)),
            _ => Ok((command.to_owned(), index)),
        }
    }

    /// The commands of Python's `handle_command` from `\frac` to
    /// `\xleftarrow`: `None` for another.
    fn handle_argued(
        &mut self,
        command: &str,
        latex: &[char],
        index: usize,
    ) -> Read<Option<(String, usize)>> {
        let handled = match command {
            "\\frac" => {
                let (n, d, index) = self.two_blocks(latex, index)?;
                (make_fraction(&n, &d), index)
            }
            "\\sqrt" => {
                let (option, index) = self.parse_optional(latex, index)?;
                let (param, index) = self.parse_block(latex, index)?;
                (make_sqrt(strip(&option), strip(&param)), index)
            }
            _ if style(command).is_some() => {
                let (text, index) = self.parse_block(latex, index)?;
                let table = style(command).unwrap_or_default();
                let styled = text
                    .chars()
                    .map(|c| char_lookup(table, c).map_or_else(|| c.to_string(), str::to_owned));
                (styled.collect(), index)
            }
            "\\text" | "\\operatorname" | "\\mbox" | "\\textrm" | "\\textup" | "\\mathop" => {
                self.parse_block(latex, index)?
            }
            "\\left" | "\\right" => parse_delimiter(latex, index),
            "\\binom" | "\\tbinom" | "\\dbinom" => {
                let (n, k, index) = self.two_blocks(latex, index)?;
                (format!("C({n},{k})"), index)
            }
            _ => return self.handle_wrapping(command, latex, index),
        };
        Ok(Some(handled))
    }

    /// The commands of Python's `handle_command` from `\boxed` to
    /// `\xleftarrow`: `None` for another.
    fn handle_wrapping(
        &mut self,
        command: &str,
        latex: &[char],
        index: usize,
    ) -> Read<Option<(String, usize)>> {
        let handled = match command {
            "\\boxed" => wrapped(self.parse_block(latex, index)?, |t| format!("[{t}]")),
            "\\pmod" => wrapped(self.parse_block(latex, index)?, |t| format!(" (mod {t})")),
            "\\phantom" | "\\hphantom" | "\\vphantom" => {
                wrapped(self.parse_block(latex, index)?, |t| {
                    " ".repeat(t.chars().count().max(1))
                })
            }
            "\\overset" | "\\stackrel" => {
                let (over, base, index) = self.two_blocks(latex, index)?;
                let raised = try_make(tables::SUPERSCRIPTS, &over).filter(|s| !s.is_empty());
                (
                    raised.map_or_else(|| format!("{base}^({over})"), |s| format!("{base}{s}")),
                    index,
                )
            }
            "\\underset" => {
                let (under, base, index) = self.two_blocks(latex, index)?;
                let lowered = try_make(tables::SUBSCRIPTS, &under).filter(|s| !s.is_empty());
                (
                    lowered.map_or_else(|| format!("{base}_({under})"), |s| format!("{base}{s}")),
                    index,
                )
            }
            "\\substack" => {
                let (text, index) = self.parse_block(latex, index)?;
                let lines: Read<Vec<String>> = rows_of(&text)
                    .into_iter()
                    .map(|l| self.parse_str(l))
                    .collect();
                (lines?.join(", "), index)
            }
            "\\color" => (String::new(), self.parse_block(latex, index)?.1),
            "\\cancel" | "\\bcancel" | "\\xcancel" | "\\sout" | "\\underbrace" => {
                wrapped(self.parse_block(latex, index)?, |t| {
                    translate_combining("\\underline", &t)
                })
            }
            "\\overbrace" => wrapped(self.parse_block(latex, index)?, |t| {
                translate_combining("\\overline", &t)
            }),
            "\\xrightarrow" | "\\xleftarrow" => {
                let arrow = if command == "\\xrightarrow" {
                    '\u{2192}'
                } else {
                    '\u{2190}'
                };
                wrapped(self.parse_block(latex, index)?, |t| {
                    if strip(&t).is_empty() {
                        arrow.to_string()
                    } else {
                        format!("{arrow}({t})")
                    }
                })
            }
            _ => return Ok(None),
        };
        Ok(Some(handled))
    }

    /// Python's `_render_environment(env_name, content)`.
    fn render_environment(&mut self, name: &str, content: &str) -> Read<String> {
        let matrix = match name {
            "matrix" | "smallmatrix" => Some(("", "")),
            "pmatrix" => Some(("(", ")")),
            "bmatrix" => Some(("[", "]")),
            "Bmatrix" => Some(("{", "}")),
            "vmatrix" => Some(("|", "|")),
            "Vmatrix" => Some(("\u{2016}", "\u{2016}")),
            _ => None,
        };
        if let Some((left, right)) = matrix {
            return self.render_matrix(content, left, right, name == "smallmatrix");
        }
        match name {
            "cases" => self.render_cases(content),
            "align" | "aligned" | "gather" | "gathered" | "equation" | "equation*" | "multline"
            | "multline*" | "split" | "flalign" | "flalign*" => {
                let rows: Read<Vec<String>> = rows_of(content)
                    .into_iter()
                    .map(|row| self.parse_str(&row.replace('&', " ")))
                    .collect();
                Ok(rows?.join("\n"))
            }
            "array" => {
                let stripped = lstrip(content);
                let skipped = stripped
                    .strip_prefix('{')
                    .and_then(|rest| rest.find('}').map(|close| &rest[close + 1..]));
                self.render_matrix(skipped.unwrap_or(content), "", "", false)
            }
            _ => self.parse_str(content),
        }
    }

    /// Python's `_render_matrix(content, left, right, compact)`.
    fn render_matrix(
        &mut self,
        content: &str,
        left: &str,
        right: &str,
        compact: bool,
    ) -> Read<String> {
        let mut rendered = Vec::new();
        for row in rows_of(content) {
            let cells: Read<Vec<String>> = row
                .split('&')
                .map(|cell| self.parse_str(strip(cell)))
                .collect();
            rendered.push(cells?.join(if compact { ", " } else { "  " }));
        }
        let body = rendered.join(if compact { "; " } else { "\n" });
        Ok(format!("{left}{body}{right}"))
    }

    /// Python's `_render_cases(content)`.
    fn render_cases(&mut self, content: &str) -> Read<String> {
        let mut parts = Vec::new();
        for row in rows_of(content) {
            let mut segments = row.splitn(2, '&');
            let value = self.parse_str(strip(segments.next().unwrap_or_default()))?;
            let condition = match segments.next() {
                Some(condition) => self.parse_str(strip(condition))?,
                None => String::new(),
            };
            parts.push(if condition.is_empty() {
                value
            } else {
                format!("{value}, {condition}")
            });
        }
        let last = parts.len().saturating_sub(1);
        let lines = parts.iter().enumerate().map(|(at, part)| {
            let brace = match at {
                0 => '\u{23a7}',
                _ if at == last => '\u{23a9}',
                _ => '\u{23a8}',
            };
            format!("{brace} {part}")
        });
        Ok(lines.collect::<Vec<_>>().join("\n"))
    }
}

/// A block's text through `f`, at the block's end.
fn wrapped((text, index): (String, usize), f: impl FnOnce(String) -> String) -> (String, usize) {
    (f(text), index)
}

/// Python's mixed fraction: a `\frac` right after a digit is set apart from
/// it by a space.
fn space_a_mixed_fraction(command: &str, result: &mut [String]) {
    if command != "\\frac" {
        return;
    }
    if let Some(last) = result.last_mut()
        && last.chars().next_back().is_some_and(is_digit)
    {
        last.push(' ');
    }
}

/// Python's `\not`: the negation of the command or the character that
/// follows, or the combining long solidus alone at the end.
fn negated(latex: &[char], index: usize) -> (String, usize) {
    match latex.get(index) {
        None => ("\u{338}".to_owned(), index),
        Some('\\') => {
            let (next, next_index) = parse_command(latex, index);
            let shown = symbol(&next).map_or(next.as_str(), |s| s).to_owned();
            (make_not(&shown), next_index)
        }
        Some(&c) => (make_not(&c.to_string()), index + 1),
    }
}

/// The index past the group `open` starts at `start`: past its closing
/// `close`, or the end where none closes it.
fn closing(latex: &[char], start: usize, open: char, close: char) -> usize {
    let mut level = 1;
    let mut pos = start + 1;
    while pos < latex.len() && level > 0 {
        if latex[pos] == open {
            level += 1;
        } else if latex[pos] == close {
            level -= 1;
        }
        pos += 1;
    }
    pos
}
