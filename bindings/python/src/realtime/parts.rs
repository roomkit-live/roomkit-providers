//! Decode the SDK's ordered text and image tool results.
use roomkit_ai::{AiImagePart, AiTextPart, ToolResultPart};

#[derive(serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Part {
    Text {
        text: String,
    },
    Image {
        url: String,
        mime_type: Option<String>,
    },
}
pub(super) fn parse(raw: &str) -> serde_json::Result<Vec<ToolResultPart>> {
    Ok(serde_json::from_str::<Vec<Part>>(raw)?
        .into_iter()
        .map(|part| match part {
            Part::Text { text } => ToolResultPart::Text(AiTextPart::new(text)),
            Part::Image { url, mime_type } => ToolResultPart::Image(AiImagePart { url, mime_type }),
        })
        .collect())
}
