//! Render Markdown as terminal text. Never execute HTML or link destinations.

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

pub(crate) fn paint(enabled: bool, color: &str, text: &str) -> String {
    if enabled {
        format!("{color}{text}\x1b[0m")
    } else {
        text.to_owned()
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "only render supported markup and ignore other formatting instructions"
)]
pub(crate) fn render(source: &str, color: bool) -> String {
    let mut output = String::new();
    let mut lists = Vec::new();
    let mut bold = 0_u32;
    let mut italic = 0_u32;
    for event in Parser::new(source) {
        match event {
            Event::Start(Tag::Heading { .. } | Tag::Strong) => bold += 1,
            Event::Start(Tag::Emphasis) => italic += 1,
            Event::End(TagEnd::Strong) => bold = bold.saturating_sub(1),
            Event::End(TagEnd::Emphasis) => italic = italic.saturating_sub(1),
            Event::Start(Tag::List(start)) => lists.push(start),
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                output.push_str(&"  ".repeat(lists.len().saturating_sub(1)));
                if let Some(Some(n)) = lists.last_mut() {
                    output.push_str(&n.to_string());
                    output.push_str(". ");
                    *n = n.saturating_add(1);
                } else {
                    output.push_str("• ");
                }
            }
            Event::Start(Tag::BlockQuote(_)) => output.push_str("│ "),
            Event::Text(text) => {
                let text: String = text
                    .chars()
                    .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                    .collect();
                let style = match (bold > 0, italic > 0) {
                    (true, true) => "\x1b[1;3m",
                    (true, false) => "\x1b[1m",
                    (false, true) => "\x1b[3m",
                    _ => "",
                };
                output.push_str(&paint(color && !style.is_empty(), style, &text));
            }
            Event::Code(text) => output.push_str(&paint(color, "\x1b[36m", &text)),
            Event::Rule => output.push_str("────\n"),
            Event::HardBreak | Event::SoftBreak => output.push('\n'),
            Event::End(
                tag @ (TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::CodeBlock),
            ) => {
                if matches!(tag, TagEnd::Heading(_)) {
                    bold = bold.saturating_sub(1);
                }
                if !output.ends_with('\n') {
                    output.push('\n');
                }
            }
            _ => {}
        }
    }
    output.trim_end().to_owned()
}

/// Last complete block separated by a blank line. Let the Markdown parser
/// identify code fences so a blank line in source code stays in the block.
pub(crate) fn boundary(text: &str) -> Option<usize> {
    if !text.contains("\n\n") {
        return None;
    }
    let mut depth = 0_u32;
    let mut last = None;
    for (event, range) in Parser::new(text).into_offset_iter() {
        if let Event::Start(_) = event {
            depth += 1;
        }
        if let Event::End(_) = event {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                let (head, tail) = text.split_at(range.end);
                if tail.starts_with("\n\n") {
                    last = Some(range.end + 2);
                } else if head.ends_with('\n') && tail.starts_with('\n') {
                    last = Some(range.end + 1);
                }
            }
        }
    }
    last
}
