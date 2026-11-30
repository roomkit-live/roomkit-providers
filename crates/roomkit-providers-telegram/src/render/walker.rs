//! telegramify-markdown's `EventWalker` (`converter.py`), ported: the walk
//! over the parser's events that writes the plain text Telegram shows and
//! the entities that format it, and marks where each code block lies.
//!
//! Offsets of entities count UTF-16 code units, as Telegram's do. A
//! segment's text bounds are byte offsets of the written text (Python's
//! are character indices: both slice the same text).

#![expect(
    clippy::indexing_slicing,
    reason = "a port of Python's index arithmetic: a table's column widths are as many as its \
              widest row"
)]

use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Tag, TagEnd};

use super::latex;
use super::python::{all_digits, strip};
use super::{MessageEntity, utf16_len};

/// The symbols the walk writes: telegramify-markdown's default `Symbol`.
mod symbol {
    pub(super) const HEADING_1: &str = "\u{1f4cc}";
    pub(super) const HEADING_2: &str = "\u{270f}";
    pub(super) const HEADING_3: &str = "\u{1f4da}";
    pub(super) const HEADING_4: &str = "\u{1f516}";
    pub(super) const IMAGE: &str = "\u{1f5bc}";
    pub(super) const TASK_COMPLETED: &str = "\u{2705}";
    pub(super) const TASK_UNCOMPLETED: &str = "\u{2611}";
    pub(super) const HORIZONTAL_RULE: &str =
        "\u{2014}\u{2014}\u{2014}\u{2014}\u{2014}\u{2014}\u{2014}\u{2014}";
    pub(super) const UNORDERED_LIST_ITEM: &str = "\u{2981}";
    pub(super) const ORDERED_LIST_SUFFIX: &str = ".";
}

/// A blockquote longer than this, in UTF-16 code units, is sent
/// expandable: the default config's `cite_expandable`.
const EXPANDABLE_ABOVE: usize = 200;

/// A region of the written text and what wrote it: Python's `Segment`.
#[derive(Debug)]
pub(super) struct Segment {
    pub(super) mermaid: bool,
    pub(super) text: Range<usize>,
    pub(super) utf16: Range<usize>,
    pub(super) language: String,
    pub(super) raw_code: String,
}

/// What the walk wrote: the text, its entities and its code blocks.
pub(super) struct Walked {
    pub(super) text: String,
    pub(super) entities: Vec<MessageEntity>,
    pub(super) segments: Vec<Segment>,
}

/// Python's `_TextBuffer`: the text written so far, by parts, and its
/// length in UTF-16 code units.
#[derive(Default)]
struct Buffer {
    parts: Vec<String>,
    utf16: usize,
    bytes: usize,
}

impl Buffer {
    fn write(&mut self, text: &str) {
        self.utf16 += utf16_len(text);
        self.bytes += text.len();
        self.parts.push(text.to_owned());
    }

    fn trailing_newlines(&self) -> usize {
        let chars = self.parts.iter().rev().flat_map(|part| part.chars().rev());
        chars.take_while(|&c| c == '\n').count()
    }

    fn pop_last(&mut self) {
        if let Some(part) = self.parts.pop() {
            self.utf16 -= utf16_len(&part);
            self.bytes -= part.len();
        }
    }
}

/// Python's `_EntityScope`: an entity opened and not closed yet.
struct Scope {
    kind: &'static str,
    start: usize,
    url: Option<String>,
    custom_emoji_id: Option<String>,
}

impl Scope {
    fn new(kind: &'static str, start: usize) -> Self {
        Self {
            kind,
            start,
            url: None,
            custom_emoji_id: None,
        }
    }
}

/// Python's `EventWalker`.
pub(super) struct Walker<'s> {
    buf: Buffer,
    stack: Vec<Scope>,
    entities: Vec<MessageEntity>,
    segments: Vec<Segment>,
    source: &'s [u8],
    block_count: usize,
    last_block_start: Option<usize>,
    list_stack: Vec<Option<u64>>,
    item_indent: String,
    table_rows: Vec<Vec<String>>,
    current_row: Vec<String>,
    cell_parts: Vec<String>,
    in_table_cell: bool,
    in_code_block: bool,
    code_block_lang: String,
    code_block_parts: Vec<String>,
    code_block_start: Option<usize>,
    heading_entities: &'static [&'static str],
    blockquotes: Vec<Scope>,
}

impl<'s> Walker<'s> {
    /// A walk over the events of `source`, the text the parser read.
    pub(super) fn new(source: &'s str) -> Self {
        Self {
            buf: Buffer::default(),
            stack: Vec::new(),
            entities: Vec::new(),
            segments: Vec::new(),
            source: source.as_bytes(),
            block_count: 0,
            last_block_start: None,
            list_stack: Vec::new(),
            item_indent: String::new(),
            table_rows: Vec::new(),
            current_row: Vec::new(),
            cell_parts: Vec::new(),
            in_table_cell: false,
            in_code_block: false,
            code_block_lang: String::new(),
            code_block_parts: Vec::new(),
            code_block_start: None,
            heading_entities: &[],
            blockquotes: Vec::new(),
        }
    }

    /// Python's `walk(events)`.
    pub(super) fn walk(mut self, events: Vec<(Event<'_>, Range<usize>)>) -> Walked {
        for (event, range) in events {
            self.handle(event, &range);
        }
        for entity in &mut self.entities {
            if entity.kind == "blockquote" && entity.length > EXPANDABLE_ABOVE {
                entity.kind = "expandable_blockquote";
            }
        }
        Walked {
            text: self.buf.parts.concat(),
            entities: self.entities,
            segments: self.segments,
        }
    }

    /// Python's `_handle_event`: block HTML is ignored, as Python ignores
    /// it.
    fn handle(&mut self, event: Event<'_>, range: &Range<usize>) {
        match event {
            Event::SoftBreak => self.on_soft_break(),
            Event::HardBreak => self.on_hard_break(),
            Event::Rule => self.on_rule(range.start),
            Event::Start(tag) => self.on_start(tag, range.start),
            Event::End(tag) => self.on_end(tag),
            Event::Text(text) => self.on_text(&text),
            Event::Code(code) => self.on_inline_code(&code),
            Event::InlineMath(math) => self.on_inline_math(&math),
            Event::DisplayMath(math) => self.on_display_math(&math, range.start),
            Event::InlineHtml(html) => self.on_inline_html(&html),
            Event::TaskListMarker(checked) => self.on_task_list_marker(checked),
            Event::FootnoteReference(name) => self.on_text(&format!("[{name}]")),
            Event::Html(_) => {}
        }
    }

    /// Python's `_on_start`.
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the tags the options never give and block HTML are ignored, as Python ignores \
                  them"
    )]
    fn on_start(&mut self, tag: Tag<'_>, start: usize) {
        match tag {
            Tag::Strong => self.push("bold"),
            Tag::Emphasis => self.push("italic"),
            Tag::Strikethrough => self.push("strikethrough"),
            Tag::Paragraph => {
                if self.list_stack.is_empty() {
                    self.ensure_block_spacing(Some(start));
                }
            }
            Tag::Item => self.on_start_item(),
            Tag::TableHead | Tag::TableRow => self.current_row.clear(),
            Tag::TableCell => {
                self.cell_parts.clear();
                self.in_table_cell = true;
            }
            Tag::Heading { level, .. } => self.on_start_heading(level, start),
            Tag::CodeBlock(kind) => self.on_start_code_block(&kind, start),
            Tag::BlockQuote(_) => {
                self.ensure_block_spacing(Some(start));
                self.blockquotes
                    .push(Scope::new("blockquote", self.buf.utf16));
            }
            Tag::Link { dest_url, .. } => self.on_start_link(&dest_url),
            Tag::Image { dest_url, .. } => self.on_start_image(&dest_url),
            Tag::List(first) => {
                if self.list_stack.is_empty() {
                    self.ensure_block_spacing(Some(start));
                }
                self.list_stack.push(first);
            }
            Tag::Table(_) => {
                self.ensure_block_spacing(Some(start));
                self.table_rows.clear();
            }
            Tag::FootnoteDefinition(_) => self.ensure_block_spacing(Some(start)),
            _ => {}
        }
    }

    /// Python's `_on_end`.
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the tags the options never give and block HTML are ignored, as Python ignores \
                  them"
    )]
    fn on_end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Strong => self.pop("bold"),
            TagEnd::Emphasis => self.pop("italic"),
            TagEnd::Strikethrough => self.pop("strikethrough"),
            TagEnd::Paragraph => {
                if self.list_stack.is_empty() {
                    self.block_count += 1;
                } else if self.buf.trailing_newlines() == 0 {
                    self.buf.write("\n");
                }
            }
            TagEnd::Item => {
                if self.buf.trailing_newlines() == 0 {
                    self.buf.write("\n");
                }
            }
            TagEnd::CodeBlock => self.on_end_code_block(),
            TagEnd::Table => self.on_end_table(),
            TagEnd::TableCell => {
                self.current_row.push(self.cell_parts.concat());
                self.cell_parts.clear();
                self.in_table_cell = false;
            }
            TagEnd::TableRow | TagEnd::TableHead => {
                self.table_rows.push(std::mem::take(&mut self.current_row));
            }
            TagEnd::Link => self.pop("text_link"),
            TagEnd::Image => self.pop_any(),
            TagEnd::Heading(_) => {
                for kind in self.heading_entities.iter().rev() {
                    self.pop(kind);
                }
                self.heading_entities = &[];
                self.block_count += 1;
            }
            TagEnd::BlockQuote(_) => self.on_end_blockquote(),
            TagEnd::List(_) => {
                self.list_stack.pop();
                if self.list_stack.is_empty() {
                    self.block_count += 1;
                }
            }
            _ => {}
        }
    }

    fn on_text(&mut self, text: &str) {
        if self.in_code_block {
            self.code_block_parts.push(text.to_owned());
        } else if self.in_table_cell {
            self.cell_parts.push(text.to_owned());
        } else {
            self.buf.write(text);
        }
    }

    fn on_soft_break(&mut self) {
        if self.in_code_block {
            self.code_block_parts.push("\n".to_owned());
        } else if self.in_table_cell {
            self.cell_parts.push(" ".to_owned());
        } else {
            self.buf.write("\n");
        }
    }

    fn on_hard_break(&mut self) {
        if self.in_code_block {
            self.code_block_parts.push("\n".to_owned());
        } else {
            self.buf.write("\n");
        }
    }

    fn on_rule(&mut self, start: usize) {
        self.ensure_block_spacing(Some(start));
        self.buf.write(symbol::HORIZONTAL_RULE);
        self.block_count += 1;
    }

    /// Writes `text` as one entity of `kind`, where it is not empty.
    fn write_entity(&mut self, kind: &'static str, text: &str, language: Option<String>) {
        let start = self.buf.utf16;
        self.buf.write(text);
        let length = self.buf.utf16 - start;
        if length > 0 {
            self.entities.push(MessageEntity {
                language,
                ..MessageEntity::new(kind, start, length)
            });
        }
    }

    fn on_inline_code(&mut self, code: &str) {
        if self.in_table_cell {
            self.cell_parts.push(code.to_owned());
            return;
        }
        self.write_entity("code", code, None);
    }

    fn on_inline_math(&mut self, math: &str) {
        let converted = if latex::contains_symbols(math) {
            strip(&latex::convert(math)).trim_matches('\n').to_owned()
        } else {
            math.to_owned()
        };
        self.write_entity("code", &converted, None);
    }

    fn on_display_math(&mut self, math: &str, start: usize) {
        let converted = if latex::contains_symbols(math) {
            strip(&latex::convert(math)).to_owned()
        } else {
            math.to_owned()
        };
        self.ensure_block_spacing(Some(start));
        self.write_entity("pre", &converted, None);
        self.block_count += 1;
    }

    fn on_inline_html(&mut self, html: &str) {
        match strip(html).to_lowercase().as_str() {
            "<tg-spoiler>" => self.push("spoiler"),
            "</tg-spoiler>" => self.pop("spoiler"),
            _ => {}
        }
    }

    fn on_task_list_marker(&mut self, checked: bool) {
        let symbol = if checked {
            symbol::TASK_COMPLETED
        } else {
            symbol::TASK_UNCOMPLETED
        };
        self.buf.pop_last();
        let marker = format!("{}{symbol} ", self.item_indent);
        self.buf.write(&marker);
    }

    fn on_start_heading(&mut self, level: HeadingLevel, start: usize) {
        self.ensure_block_spacing(Some(start));
        let (prefix, entities): (&str, &'static [&'static str]) = match level {
            HeadingLevel::H1 => (symbol::HEADING_1, &["bold", "underline"]),
            HeadingLevel::H2 => (symbol::HEADING_2, &["bold", "underline"]),
            HeadingLevel::H3 => (symbol::HEADING_3, &["bold"]),
            HeadingLevel::H4 => (symbol::HEADING_4, &["bold"]),
            HeadingLevel::H5 | HeadingLevel::H6 => ("", &["italic"]),
        };
        if !prefix.is_empty() {
            self.buf.write(&format!("{prefix} "));
        }
        self.heading_entities = entities;
        for kind in entities {
            self.push(kind);
        }
    }

    fn on_start_code_block(&mut self, kind: &CodeBlockKind<'_>, start: usize) {
        self.in_code_block = true;
        self.code_block_parts.clear();
        self.code_block_start = Some(start);
        self.code_block_lang = match kind {
            CodeBlockKind::Fenced(info) => info.to_string(),
            CodeBlockKind::Indented => String::new(),
        };
    }

    fn on_end_code_block(&mut self) {
        self.in_code_block = false;
        let mut raw_code = self.code_block_parts.concat();
        if raw_code.ends_with('\n') {
            raw_code.pop();
        }
        self.ensure_block_spacing(self.code_block_start);
        let (text_start, utf16_start) = (self.buf.bytes, self.buf.utf16);
        let lang = strip(self.code_block_lang.split(',').next().unwrap_or_default()).to_owned();
        let language = (!lang.is_empty()).then(|| lang.clone());
        self.write_entity("pre", &raw_code, language);
        self.segments.push(Segment {
            mermaid: lang.to_lowercase() == "mermaid",
            text: text_start..self.buf.bytes,
            utf16: utf16_start..self.buf.utf16,
            language: lang,
            raw_code,
        });
        self.block_count += 1;
        self.code_block_lang.clear();
        self.code_block_parts.clear();
        self.code_block_start = None;
    }

    fn on_end_blockquote(&mut self) {
        if let Some(scope) = self.blockquotes.pop() {
            let length = self.buf.utf16.saturating_sub(scope.start);
            if length > 0 {
                let quote = MessageEntity::new("blockquote", scope.start, length);
                self.entities.push(quote);
            }
        }
        self.block_count += 1;
    }

    fn on_start_link(&mut self, url: &str) {
        if let Some(id) = telegram_emoji(url) {
            self.push_emoji(id);
        } else if !url.is_empty() {
            self.push_link(url);
        }
    }

    fn on_start_image(&mut self, url: &str) {
        if let Some(id) = telegram_emoji(url) {
            self.push_emoji(id);
        } else {
            self.on_text(symbol::IMAGE);
            self.push_link(url);
        }
    }

    fn on_start_item(&mut self) {
        let depth = self.list_stack.len();
        let indent = "  ".repeat(depth.saturating_sub(1));
        if self.buf.bytes > 0 && self.buf.trailing_newlines() == 0 {
            self.buf.write("\n");
        }
        let marker = match self.list_stack.last_mut() {
            Some(Some(number)) => {
                let marker = format!("{indent}{number}{} ", symbol::ORDERED_LIST_SUFFIX);
                *number += 1;
                marker
            }
            Some(None) | None => format!("{indent}{} ", symbol::UNORDERED_LIST_ITEM),
        };
        self.item_indent = indent;
        self.buf.write(&marker);
    }

    fn on_end_table(&mut self) {
        let table = format_table(&std::mem::take(&mut self.table_rows));
        self.write_entity("pre", &table, None);
        self.block_count += 1;
    }

    fn push(&mut self, kind: &'static str) {
        self.stack.push(Scope::new(kind, self.buf.utf16));
    }

    fn push_link(&mut self, url: &str) {
        let mut scope = Scope::new("text_link", self.buf.utf16);
        scope.url = Some(url.to_owned());
        self.stack.push(scope);
    }

    fn push_emoji(&mut self, id: &str) {
        let mut scope = Scope::new("custom_emoji", self.buf.utf16);
        scope.custom_emoji_id = Some(id.to_owned());
        self.stack.push(scope);
    }

    /// Python's `_pop_entity`: closes the innermost open entity of `kind`.
    fn pop(&mut self, kind: &str) {
        if let Some(at) = self.stack.iter().rposition(|scope| scope.kind == kind) {
            let scope = self.stack.remove(at);
            self.finalize(scope);
        }
    }

    /// Python's `_pop_entity_any`: closes the innermost open entity.
    fn pop_any(&mut self) {
        if let Some(scope) = self.stack.pop() {
            self.finalize(scope);
        }
    }

    fn finalize(&mut self, scope: Scope) {
        let length = self.buf.utf16.saturating_sub(scope.start);
        if length == 0 {
            return;
        }
        self.entities.push(MessageEntity {
            url: scope.url,
            custom_emoji_id: scope.custom_emoji_id,
            ..MessageEntity::new(scope.kind, scope.start, length)
        });
    }

    /// Python's `_has_extra_blank_line`: whether a blank line lies just
    /// before `next_block_start` in the source, past indentation and
    /// blockquote markers, back to the previous block's start.
    fn has_extra_blank_line(&self, next_block_start: usize) -> bool {
        let floor = self.last_block_start;
        let mut newlines = 0;
        let mut at = next_block_start;
        while at > 0 && floor.is_none_or(|floor| at - 1 > floor) {
            at -= 1;
            match self.source.get(at) {
                Some(b'\r') => {
                    if self.source.get(at + 1) == Some(&b'\n') {
                        continue;
                    }
                    newlines += 1;
                }
                Some(b'\n') => newlines += 1,
                Some(b' ' | b'\t' | b'>') => continue,
                _ => return false,
            }
            if newlines >= 2 {
                return true;
            }
        }
        false
    }

    /// Python's `_ensure_block_spacing`.
    fn ensure_block_spacing(&mut self, next_block_start: Option<usize>) {
        if self.block_count > 0 {
            let desired: usize = match next_block_start {
                None => 2,
                Some(start) if self.has_extra_blank_line(start) => 2,
                Some(_) => 1,
            };
            let needed = desired.saturating_sub(self.buf.trailing_newlines());
            if needed > 0 {
                self.buf.write(&"\n".repeat(needed));
            }
        }
        if let Some(start) = next_block_start {
            self.last_block_start = Some(start);
        }
    }
}

/// Python's `_validate_telegram_emoji`: the id of a `tg://emoji?id=` URL
/// whose id is 19 digits.
pub(super) fn telegram_emoji(url: &str) -> Option<&str> {
    let id = url.strip_prefix("tg://emoji?id=")?;
    (all_digits(id) && id.chars().count() == 19).then_some(id)
}

/// Python's `_format_table`: fixed-width columns joined by ` | `, the
/// header ruled off by dashes joined by `-+-`; widths count characters.
fn format_table(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() {
        return String::new();
    }
    let mut widths = vec![0; columns];
    for row in rows {
        for (at, cell) in row.iter().enumerate() {
            widths[at] = widths[at].max(cell.chars().count());
        }
    }
    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let cells = widths.iter().enumerate().map(|(at, &width)| {
            let cell = row.get(at).map_or("", String::as_str);
            let pad = width.saturating_sub(cell.chars().count());
            format!("{cell}{}", " ".repeat(pad))
        });
        lines.push(cells.collect::<Vec<_>>().join(" | "));
        if index == 0 && rows.len() > 1 {
            let rule = widths.iter().map(|&width| "-".repeat(width));
            lines.push(rule.collect::<Vec<_>>().join("-+-"));
        }
    }
    lines.join("\n")
}
