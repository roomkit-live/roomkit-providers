//! telegramify-markdown's `_RichHtmlWalker` (`rich.py`), in its
//! `walk_blocks` mode: the parser's events written as Telegram Rich HTML,
//! cut at each top-level block's end.
//!
//! Its quirks are kept, since Telegram is sent what they write: the inline
//! closers outlive the block that opened them (a spoiler left open closes
//! in a later paragraph), an emphasis inside an image's text writes its
//! tags before the image, and a hard break inside one writes a `<br/>`.

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Tag, TagEnd};

use super::{escape_attr, escape_text};
use crate::render::python::strip;
use crate::render::walker::telegram_emoji;

/// An image read so far: its URL, its title and the text of its alt.
struct ImageCapture {
    url: String,
    title: String,
    parts: String,
}

/// The walk's state, Python's `_RichHtmlWalker`'s members.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Python's walker's flags, one for one: the port reads as it does"
)]
pub(super) struct RichWalker {
    /// What the current block has written (`_parts`), and whether anything
    /// was, an empty piece counting.
    parts: String,
    written: bool,
    inline_closers: Vec<&'static str>,
    list_stack: Vec<&'static str>,
    pending_paragraph: bool,
    paragraph_open: bool,
    in_code_block: bool,
    code_block_lang: String,
    code_block_parts: String,
    in_table_head: bool,
    in_table_cell: bool,
    table_alignments: Vec<Alignment>,
    table_rows: Vec<Vec<(String, bool)>>,
    current_row: Vec<(String, bool)>,
    cell_parts: String,
    image: Option<ImageCapture>,
    block_depth: i64,
    blocks: Vec<String>,
}

/// A heading's level as a number: Python's `_heading_level`.
fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

impl RichWalker {
    /// Python's `walk_blocks(events)`: each top-level block's HTML.
    pub(super) fn walk_blocks<'e>(
        mut self,
        events: impl IntoIterator<Item = Event<'e>>,
    ) -> Vec<String> {
        for event in events {
            self.handle(event);
        }
        self.close_paragraph();
        self.flush_block();
        self.blocks
    }

    fn handle(&mut self, event: Event<'_>) {
        match event {
            Event::SoftBreak => self.on_soft_break(),
            Event::HardBreak => self.on_hard_break(),
            Event::Rule => {
                self.close_paragraph();
                self.enter_block();
                self.emit("<hr/>");
                self.leave_block();
            }
            Event::Start(tag) => self.on_start(tag),
            Event::End(tag) => self.on_end(tag),
            Event::Text(text) => self.on_text(&text),
            Event::Code(code) => self.on_inline_code(&code),
            Event::InlineMath(math) => {
                self.write_inline(&format!("<tg-math>{}</tg-math>", escape_text(&math)));
            }
            Event::DisplayMath(math) => {
                self.close_paragraph();
                self.enter_block();
                self.emit(&format!(
                    "<tg-math-block>{}</tg-math-block>",
                    escape_text(&math)
                ));
                self.leave_block();
            }
            Event::InlineHtml(html) => self.on_inline_html(&html),
            Event::Html(html) => self.write_inline(&escape_text(&html)),
            // A Rich HTML checkbox, emitted (not written inline) so that it
            // stays the item's first child where a loose item opens a `<p>`.
            Event::TaskListMarker(checked) => {
                let checked = if checked { " checked" } else { "" };
                self.emit(&format!("<input type=\"checkbox\"{checked}/>"));
            }
            Event::FootnoteReference(label) => {
                let href = escape_attr(&format!("#{label}"));
                let shown = escape_text(&format!("[{label}]"));
                self.write_inline(&format!("<a href=\"{href}\">{shown}</a>"));
            }
        }
    }

    fn on_inline_html(&mut self, value: &str) {
        let tag = strip(value);
        if tag.eq_ignore_ascii_case("<tg-spoiler>") {
            self.open_inline("<tg-spoiler>", "</tg-spoiler>");
        } else if tag.eq_ignore_ascii_case("</tg-spoiler>") {
            self.close_inline();
        } else {
            self.write_inline(&escape_text(value));
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "Python's walker reads no other tag: those the options leave off never come"
    )]
    fn on_start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Strong => self.open_inline("<b>", "</b>"),
            Tag::Emphasis => self.open_inline("<i>", "</i>"),
            Tag::Strikethrough => self.open_inline("<s>", "</s>"),
            Tag::Paragraph | Tag::HtmlBlock => {
                self.enter_block();
                self.pending_paragraph = true;
            }
            Tag::Item => {
                self.close_paragraph();
                self.emit("<li>");
            }
            Tag::TableHead => {
                self.current_row.clear();
                self.in_table_head = true;
            }
            Tag::TableRow => self.current_row.clear(),
            Tag::TableCell => {
                self.cell_parts.clear();
                self.in_table_cell = true;
            }
            Tag::Heading { level, .. } => {
                self.enter_block();
                self.close_paragraph();
                self.emit(&format!("<h{}>", heading_level(level)));
            }
            Tag::CodeBlock(kind) => {
                self.enter_block();
                self.on_start_code_block(&kind);
            }
            Tag::BlockQuote(_) => {
                self.enter_block();
                self.close_paragraph();
                self.emit("<blockquote>");
            }
            Tag::Link { dest_url, .. } => self.on_start_link(&dest_url),
            Tag::Image {
                dest_url, title, ..
            } => {
                self.image = Some(ImageCapture {
                    url: dest_url.into_string(),
                    title: title.into_string(),
                    parts: String::new(),
                });
            }
            Tag::List(start) => {
                self.enter_block();
                self.on_start_list(start);
            }
            Tag::Table(alignments) => {
                self.enter_block();
                self.close_paragraph();
                self.table_alignments = alignments;
                self.table_rows.clear();
            }
            Tag::FootnoteDefinition(label) => {
                self.enter_block();
                self.close_paragraph();
                let name = escape_attr(&label);
                self.emit(&format!("<tg-reference name=\"{name}\">"));
            }
            _ => {}
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "Python's walker reads no other tag: those the options leave off never come"
    )]
    fn on_end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough | TagEnd::Link => {
                self.close_inline();
            }
            TagEnd::Paragraph | TagEnd::HtmlBlock => {
                self.close_paragraph();
                self.leave_block();
            }
            TagEnd::Item => {
                self.close_paragraph();
                self.emit("</li>");
            }
            TagEnd::CodeBlock => {
                self.on_end_code_block();
                self.leave_block();
            }
            TagEnd::Table => {
                self.on_end_table();
                self.leave_block();
            }
            TagEnd::TableCell => {
                self.close_inlines();
                let content = std::mem::take(&mut self.cell_parts);
                self.current_row.push((content, self.in_table_head));
                self.in_table_cell = false;
            }
            TagEnd::TableRow => self.on_end_table_row(),
            TagEnd::TableHead => {
                self.on_end_table_row();
                self.in_table_head = false;
            }
            TagEnd::Image => self.on_end_image(),
            TagEnd::FootnoteDefinition => {
                self.close_paragraph();
                self.emit("</tg-reference>");
                self.leave_block();
            }
            TagEnd::Heading(level) => {
                self.close_inlines();
                self.emit(&format!("</h{}>", heading_level(level)));
                self.leave_block();
            }
            TagEnd::BlockQuote(_) => {
                self.close_paragraph();
                self.emit("</blockquote>");
                self.leave_block();
            }
            TagEnd::List(_) => {
                self.close_paragraph();
                if let Some(tag) = self.list_stack.pop() {
                    self.emit(&format!("</{tag}>"));
                }
                self.leave_block();
            }
            _ => {}
        }
    }

    fn on_text(&mut self, text: &str) {
        if self.in_code_block {
            self.code_block_parts.push_str(text);
        } else if let Some(image) = &mut self.image {
            image.parts.push_str(text);
        } else {
            self.write_inline(&escape_text(text));
        }
    }

    fn on_soft_break(&mut self) {
        if self.in_code_block {
            self.code_block_parts.push('\n');
        } else if let Some(image) = &mut self.image {
            image.parts.push(' ');
        } else {
            self.write_inline("<br/>");
        }
    }

    fn on_hard_break(&mut self) {
        if self.in_code_block {
            self.code_block_parts.push('\n');
        } else {
            self.write_inline("<br/>");
        }
    }

    fn on_inline_code(&mut self, code: &str) {
        if let Some(image) = &mut self.image {
            image.parts.push_str(code);
        } else {
            self.write_inline(&format!("<code>{}</code>", escape_text(code)));
        }
    }

    fn on_start_code_block(&mut self, kind: &CodeBlockKind<'_>) {
        self.close_paragraph();
        self.in_code_block = true;
        self.code_block_parts.clear();
        self.code_block_lang = match kind {
            CodeBlockKind::Fenced(language) => language.to_string(),
            CodeBlockKind::Indented => String::new(),
        };
    }

    /// Python's `_on_end_code_block`: the code without its last line break,
    /// as a math block, a code block of its language, or a code block.
    fn on_end_code_block(&mut self) {
        self.in_code_block = false;
        let mut raw = std::mem::take(&mut self.code_block_parts);
        if raw.ends_with('\n') {
            raw.pop();
        }
        let language = std::mem::take(&mut self.code_block_lang);
        let language = strip(language.split(',').next().unwrap_or_default());
        let escaped = escape_text(&raw);
        if language.eq_ignore_ascii_case("math") {
            self.emit(&format!("<tg-math-block>{escaped}</tg-math-block>"));
        } else if language.is_empty() {
            self.emit(&format!("<pre>{escaped}</pre>"));
        } else {
            let class = escape_attr(&format!("language-{language}"));
            self.emit(&format!(
                "<pre><code class=\"{class}\">{escaped}</code></pre>"
            ));
        }
    }

    fn on_start_link(&mut self, url: &str) {
        if let Some(id) = telegram_emoji(url) {
            let open = format!("<tg-emoji emoji-id=\"{}\">", escape_attr(id));
            self.open_inline(&open, "</tg-emoji>");
        } else if url.is_empty() {
            self.inline_closers.push("");
        } else {
            let open = format!("<a href=\"{}\">", escape_attr(url));
            self.open_inline(&open, "</a>");
        }
    }

    /// Python's `_on_end_image`: a custom emoji, an image, a link to what
    /// is no web image, or the image's text alone.
    fn on_end_image(&mut self) {
        let Some(image) = self.image.take() else {
            return;
        };
        let alt = image.parts;
        let written = if let Some(id) = telegram_emoji(&image.url) {
            let (id, alt) = (escape_attr(id), escape_text(&alt));
            format!("<tg-emoji emoji-id=\"{id}\">{alt}</tg-emoji>")
        } else if image.url.starts_with("http://") || image.url.starts_with("https://") {
            let mut attributes = vec![
                format!("src=\"{}\"", escape_attr(&image.url)),
                format!("alt=\"{}\"", escape_attr(&alt)),
            ];
            if !image.title.is_empty() {
                attributes.push(format!("title=\"{}\"", escape_attr(&image.title)));
            }
            format!("<img {}/>", attributes.join(" "))
        } else if image.url.is_empty() {
            escape_text(&alt)
        } else {
            let shown = if alt.is_empty() { &image.url } else { &alt };
            format!(
                "<a href=\"{}\">{}</a>",
                escape_attr(&image.url),
                escape_text(shown)
            )
        };
        self.write_inline(&written);
    }

    fn on_start_list(&mut self, start: Option<u64>) {
        self.close_paragraph();
        match start {
            None => {
                self.emit("<ul>");
                self.list_stack.push("ul");
            }
            Some(number) => {
                self.emit(&format!("<ol start=\"{number}\">"));
                self.list_stack.push("ol");
            }
        }
    }

    fn on_end_table_row(&mut self) {
        let row = std::mem::take(&mut self.current_row);
        if !row.is_empty() {
            self.table_rows.push(row);
        }
    }

    /// Python's `_on_end_table`: the rows read, each cell a header's or a
    /// body's, aligned as its column is.
    fn on_end_table(&mut self) {
        let rows: Vec<String> = std::mem::take(&mut self.table_rows)
            .iter()
            .map(|row| {
                let cells: Vec<String> = row
                    .iter()
                    .enumerate()
                    .map(|(index, (content, is_header))| {
                        let tag = if *is_header { "th" } else { "td" };
                        let align = self.table_alignment(index);
                        format!("<{tag}{align}>{content}</{tag}>")
                    })
                    .collect();
                format!("<tr>{}</tr>", cells.concat())
            })
            .collect();
        self.emit(&format!("<table>{}</table>", rows.concat()));
        self.table_alignments.clear();
    }

    /// The `align` attribute of the column `index`: Python's
    /// `_table_alignment`.
    fn table_alignment(&self, index: usize) -> &'static str {
        match self.table_alignments.get(index) {
            Some(Alignment::Left) => " align=\"left\"",
            Some(Alignment::Center) => " align=\"center\"",
            Some(Alignment::Right) => " align=\"right\"",
            Some(Alignment::None) | None => "",
        }
    }

    fn enter_block(&mut self) {
        self.block_depth += 1;
    }

    fn leave_block(&mut self) {
        self.block_depth -= 1;
        if self.block_depth == 0 {
            self.flush_block();
        }
    }

    fn flush_block(&mut self) {
        if !self.written {
            return;
        }
        self.blocks.push(std::mem::take(&mut self.parts));
        self.written = false;
    }

    fn open_inline(&mut self, open: &str, close: &'static str) {
        self.write_inline(open);
        self.inline_closers.push(close);
    }

    fn close_inline(&mut self) {
        if let Some(closer) = self.inline_closers.pop()
            && !closer.is_empty()
        {
            self.write_inline(closer);
        }
    }

    /// Inline tags never outlive their leaf block: a spoiler is raw inline
    /// HTML whose `||` pair may straddle two blocks (telegramify-markdown
    /// 1.4.4).
    fn close_inlines(&mut self) {
        while !self.inline_closers.is_empty() {
            self.close_inline();
        }
    }

    fn write_inline(&mut self, value: &str) {
        self.open_paragraph_if_pending();
        self.emit(value);
    }

    fn emit(&mut self, value: &str) {
        if self.in_table_cell {
            self.cell_parts.push_str(value);
        } else {
            self.push_part(value);
        }
    }

    fn push_part(&mut self, value: &str) {
        self.parts.push_str(value);
        self.written = true;
    }

    fn open_paragraph_if_pending(&mut self) {
        if self.pending_paragraph && !self.paragraph_open && !self.in_table_cell {
            self.push_part("<p>");
            self.paragraph_open = true;
        }
        self.pending_paragraph = false;
    }

    fn close_paragraph(&mut self) {
        self.close_inlines();
        self.pending_paragraph = false;
        if self.paragraph_open {
            self.push_part("</p>");
            self.paragraph_open = false;
        }
    }
}
