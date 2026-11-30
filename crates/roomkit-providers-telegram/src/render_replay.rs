//! The rendering held to the cases captured on telegramify-markdown 1.4.0
//! (`tests/fixtures/python_telegram_render_cases.json`, written by
//! `scripts/generate_telegram_render_cases.py`): for each Markdown text,
//! the same message text and entities (`convert`), and the same messages
//! (`telegramify`).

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
