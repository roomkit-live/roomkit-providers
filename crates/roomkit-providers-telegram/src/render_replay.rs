//! The rendering held to the cases captured on telegramify-markdown 1.4.0
//! (`tests/fixtures/python_telegram_render_cases.json`, written by
//! `scripts/generate_telegram_render_cases.py`): for each Markdown text,
//! the same message text and entities (`convert`), the same messages
//! (`telegramify`), and the same Rich Messages (`telegramify_rich`), on
//! the texts past a Rich Message's limits too; and the same binning of a
//! text's rich blocks under smaller budgets (`splits`).

use serde_json::{Value, json};

use crate::render::{self, MessageEntity, Piece};

const FIXTURE: &str = include_str!("../tests/fixtures/python_telegram_render_cases.json");

fn entities(entities: &[MessageEntity]) -> Value {
    Value::Array(entities.iter().map(MessageEntity::to_json).collect())
}

fn piece(piece: &Piece) -> Value {
    match piece {
        Piece::Text { text, entities: e } => {
            json!({"type": "text", "text": text, "entities": entities(e)})
        }
        Piece::File {
            file_name,
            file_data,
        } => json!({
            "type": "file",
            "file_name": file_name,
            "file_data": String::from_utf8_lossy(file_data),
        }),
    }
}

/// What the port makes of `markdown`, in the fixture's form.
fn rendered(markdown: &str) -> (Value, Value) {
    let (text, converted) = render::convert(markdown);
    let converted = json!({"text": text, "entities": entities(&converted)});
    let pieces = render::telegramify(markdown);
    (converted, Value::Array(pieces.iter().map(piece).collect()))
}

#[test]
fn every_text_is_rendered_as_telegramify_markdown_renders_it() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap_or_default();
    let cases = fixture["cases"].as_array().cloned().unwrap_or_default();
    assert!(cases.len() > 700, "the fixture holds its cases");
    let mut wrong = Vec::new();
    for case in &cases {
        let markdown = case["markdown"].as_str().unwrap_or_default();
        let (converted, pieces) = rendered(markdown);
        if converted != case["convert"] {
            wrong.push(format!(
                "{}: convert\n  python: {}\n  rust:   {converted}",
                case["name"], case["convert"]
            ));
        }
        if pieces != case["telegramify"] {
            wrong.push(format!(
                "{}: telegramify\n  python: {}\n  rust:   {pieces}",
                case["name"], case["telegramify"]
            ));
        }
    }
    let shown: Vec<&str> = wrong.iter().take(8).map(String::as_str).collect();
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ:\n{}",
        wrong.len(),
        cases.len() * 2,
        shown.join("\n")
    );
}

/// A conversion's messages in the fixture's form: each Rich Message's
/// `to_dict()`, or the error raised in their place.
fn rich_form(converted: Result<Vec<String>, render::Unsplittable>) -> Value {
    match converted {
        Ok(messages) => Value::Array(
            messages
                .into_iter()
                .map(|html| json!({"html": html}))
                .collect(),
        ),
        Err(error) => json!({"error": "ValueError", "message": error.to_string()}),
    }
}

/// A binning's messages in the fixture's form: each message's HTML, or the
/// error raised in their place.
fn split_form(binned: Result<Vec<String>, render::Unsplittable>) -> Value {
    match binned {
        Ok(messages) => json!(messages),
        Err(error) => json!({"error": "ValueError", "message": error.to_string()}),
    }
}

#[test]
fn every_text_is_sent_in_the_rich_messages_telegramify_markdown_makes() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap_or_default();
    let mut cases = fixture["cases"].as_array().cloned().unwrap_or_default();
    cases.extend(fixture["rich_only"].as_array().cloned().unwrap_or_default());
    assert!(cases.len() > 790, "the fixture holds its cases");
    let mut wrong = Vec::new();
    for case in &cases {
        let markdown = case["markdown"].as_str().unwrap_or_default();
        let rich = rich_form(render::telegramify_rich(markdown));
        if rich != case["rich"] {
            wrong.push(format!(
                "{}: rich\n  python: {}\n  rust:   {rich}",
                case["name"], case["rich"]
            ));
        }
    }
    let shown: Vec<&str> = wrong.iter().take(8).map(String::as_str).collect();
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ:\n{}",
        wrong.len(),
        cases.len(),
        shown.join("\n")
    );
}

#[test]
fn every_text_s_blocks_are_binned_as_telegramify_markdown_bins_them() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap_or_default();
    let splits = fixture["splits"].as_array().cloned().unwrap_or_default();
    assert!(splits.len() > 800, "the fixture holds its splits");
    let mut wrong = Vec::new();
    for split in &splits {
        let markdown = split["markdown"].as_str().unwrap_or_default();
        let limit = |name: &str| {
            split[name]
                .as_u64()
                .and_then(|limit| usize::try_from(limit).ok())
                .unwrap_or_default()
        };
        let binned = render::binned(markdown, limit("byte_limit"), limit("block_limit"));
        let messages = split_form(binned);
        if messages != split["messages"] {
            wrong.push(format!(
                "{}: messages\n  python: {}\n  rust:   {messages}",
                split["name"], split["messages"]
            ));
        }
    }
    let shown: Vec<&str> = wrong.iter().take(8).map(String::as_str).collect();
    assert!(
        wrong.is_empty(),
        "{} of {} splits differ:\n{}",
        wrong.len(),
        splits.len(),
        shown.join("\n")
    );
}
