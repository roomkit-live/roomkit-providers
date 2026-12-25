//! Realtime takes a string output. Readable images follow as one user message.
use super::{Action, message};
use roomkit_ai::{ToolResultPart, image_part_base64};
use serde_json::{Value, json};

pub(super) fn parts(id: &str, parts: &[ToolResultPart], detail: Option<&str>) -> Action {
    let mut lines = Vec::new();
    let mut content = Vec::new();
    for part in parts {
        match part {
            ToolResultPart::Text(t) => lines.push(t.text.as_str()),
            ToolResultPart::Image(image) => {
                lines.push("[image]");
                let Ok((mime, data)) = image_part_base64(image, "openai") else {
                    continue;
                };
                if data.is_empty() || !matches!(mime.as_str(), "image/png" | "image/jpeg") {
                    continue;
                }
                if content.is_empty() {
                    content.push(json!({"type":"input_text","text":"The images of the tool result above, in order:"}));
                }
                let mut item =
                    json!({"type":"input_image","image_url":format!("data:{mime};base64,{data}")});
                if let Some(detail) = detail
                    && let Some(map) = item.as_object_mut()
                {
                    map.insert("detail".into(), json!(detail));
                }
                content.push(item);
            }
        }
    }
    let images = (!content.is_empty()).then(|| message("user", &Value::Array(content)));
    Action::Result(id.into(), lines.join("\n"), images)
}
