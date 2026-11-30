//! Markdown rendered as Telegram shows it: telegramify-markdown 1.4.0
//! (MIT, Copyright (c) 2024 Jasmine), the formatter RoomKit's Python
//! provider renders a message with, ported on the parser it is built on,
//! pulldown-cmark (pyromark wraps its 0.13.4 for it; this port takes the
//! patched 0.13.6, the same events on every case).
//!
//! - [`convert`]: a Markdown text as one message's plain text and the
//!   entities that format it (bold, links, code, quotes...), headings,
//!   lists and tables written as Telegram can show them.
//! - [`telegramify`]: the same text as the messages it is sent in, split
//!   under Telegram's 4096 UTF-16 code units, each code block of at least
//!   [`CODE_BLOCK_FILE_LINES`] lines sent as a file of its own.
//! - [`telegramify_rich`]: the same text as Bot API 10.1 Rich Messages,
//!   each the Rich HTML of its blocks (telegramify-markdown's rich path).
//!
//! All three are held to what telegramify-markdown gives the same text,
//! case by case (`tests/fixtures/python_telegram_render_cases.json`). Two
//! differences are named: Python's string methods are read on the Unicode
//! database of `unicode-properties`, not Python's (a character the two
//! versions class otherwise is read otherwise), and a formula nested past
//! the depth this port follows is kept as written where Python keeps it as
//! written at its own recursion limit.

mod files;
mod latex;
mod preprocess;
mod python;
mod rich;
mod split;
mod walker;

use serde_json::{Map, Value, json};

pub(crate) use self::rich::telegramify_rich;
#[cfg(test)]
pub(crate) use self::rich::{Unsplittable, binned};
pub(crate) use self::split::telegramify;

/// The Bot API's limit on a message's text, in UTF-16 code units.
pub(crate) const MAX_MESSAGE_LENGTH: usize = 4096;

/// The fewest lines a code block is sent as a file with, as RoomKit's
/// Python provider asks telegramify-markdown (`min_file_lines`): shorter
/// ones stay in the message.
pub(crate) const CODE_BLOCK_FILE_LINES: usize = 40;

/// A Telegram `MessageEntity`: a stretch of a message's text and how it is
/// shown. Its offset and length count UTF-16 code units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MessageEntity {
    /// The entity's type (`bold`, `text_link`, `pre`...).
    pub(crate) kind: &'static str,
    /// Where it starts.
    pub(crate) offset: usize,
    /// How long it is.
    pub(crate) length: usize,
    /// A link's URL.
    pub(crate) url: Option<String>,
    /// A code block's language.
    pub(crate) language: Option<String>,
    /// A custom emoji's id.
    pub(crate) custom_emoji_id: Option<String>,
}

impl MessageEntity {
    fn new(kind: &'static str, offset: usize, length: usize) -> Self {
        Self {
            kind,
            offset,
            length,
            url: None,
            language: None,
            custom_emoji_id: None,
        }
    }

    /// The entity as the Bot API takes it: telegramify-markdown's
    /// `to_dict`, the members it has and no others, in its order.
    #[must_use]
    pub(crate) fn to_json(&self) -> Value {
        let mut entity = Map::new();
        entity.insert("type".to_owned(), json!(self.kind));
        entity.insert("offset".to_owned(), json!(self.offset));
        entity.insert("length".to_owned(), json!(self.length));
        if let Some(url) = &self.url {
            entity.insert("url".to_owned(), json!(url));
        }
        if let Some(language) = &self.language {
            entity.insert("language".to_owned(), json!(language));
        }
        if let Some(id) = &self.custom_emoji_id {
            entity.insert("custom_emoji_id".to_owned(), json!(id));
        }
        Value::Object(entity)
    }
}

/// One message a text is sent in: telegramify-markdown's `Text` or
/// `File`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Piece {
    /// A text message and its entities.
    Text {
        /// The text, at most [`MAX_MESSAGE_LENGTH`] UTF-16 code units.
        text: String,
        /// The entities that format it.
        entities: Vec<MessageEntity>,
    },
    /// A code block sent as a document.
    File {
        /// The document's name.
        file_name: String,
        /// The code, in UTF-8.
        file_data: Vec<u8>,
    },
}

/// `text`'s length in UTF-16 code units: telegramify-markdown's
/// `utf16_len`.
fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// A Markdown text as one message: its plain text and its entities,
/// telegramify-markdown's `convert(text)`.
#[must_use]
pub(crate) fn convert(markdown: &str) -> (String, Vec<MessageEntity>) {
    let walked = walk(markdown);
    (walked.text, walked.entities)
}

/// The walk over `markdown` once prepared.
fn walk(markdown: &str) -> walker::Walked {
    let options = preprocess::options();
    let text = preprocess::prepared(markdown, options, true);
    let events = preprocess::events(&text, options);
    walker::Walker::new(&text).walk(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Python (telegramify-markdown 1.4.0): convert("**bold** and `code`")
    // gives ("bold and code", [bold 0+4, code 9+4]).
    #[test]
    fn bold_and_code_are_entities() {
        let (text, entities) = convert("**bold** and `code`");
        assert_eq!(text, "bold and code");
        let shown: Vec<Value> = entities.iter().map(MessageEntity::to_json).collect();
        assert_eq!(
            shown,
            [
                json!({"type": "bold", "offset": 0, "length": 4}),
                json!({"type": "code", "offset": 9, "length": 4}),
            ]
        );
    }
}
