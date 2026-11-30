//! What an SMS takes of an event's content (RFC Appendix A.1): its text
//! and the URLs of its pictures, as Python's `roomkit.providers.sms.meta`
//! reads them for every SMS provider.

use roomkit_core::model::EventContent;

/// The text an SMS carries of `content`, Python's `extract_text_body`: the
/// body of a text, a rich text (its markup included), a system message or
/// a template (none for a template without one); a picture's caption; the
/// texts of a composite's parts that are not empty, each read so, joined by
/// a space. Nothing for any other content.
#[must_use]
pub fn sms_body(content: &EventContent) -> String {
    match content {
        EventContent::Text(text) => text.body.clone(),
        EventContent::Rich(rich) => rich.body.clone(),
        EventContent::System(system) => system.body.clone(),
        EventContent::Template(template) => template.body.clone().unwrap_or_default(),
        EventContent::Media(media) => media.caption.clone().unwrap_or_default(),
        EventContent::Composite(composite) => {
            let texts = composite.parts().iter().map(sms_body);
            let texts: Vec<String> = texts.filter(|text| !text.is_empty()).collect();
            texts.join(" ")
        }
        EventContent::Location(_)
        | EventContent::Audio(_)
        | EventContent::Video(_)
        | EventContent::Edit(_)
        | EventContent::Delete(_)
        | EventContent::ToolCall(_)
        | _ => String::new(),
    }
}

/// The URLs of the pictures an SMS carries of `content`, in order, Python's
/// `extract_media_urls`: a picture's; the pictures that are parts of a
/// composite, not those of a composite inside it, whose text
/// [`sms_body`] reads all the same. None for any other content.
#[must_use]
pub fn media_urls(content: &EventContent) -> Vec<String> {
    match content {
        EventContent::Media(media) => vec![media.url.clone()],
        EventContent::Composite(composite) => {
            let parts = composite.parts().iter();
            let pictures = parts.filter_map(|part| {
                let EventContent::Media(media) = part else {
                    return None;
                };
                Some(media.url.clone())
            });
            pictures.collect()
        }
        EventContent::Text(_)
        | EventContent::Rich(_)
        | EventContent::System(_)
        | EventContent::Template(_)
        | EventContent::Location(_)
        | EventContent::Audio(_)
        | EventContent::Video(_)
        | EventContent::Edit(_)
        | EventContent::Delete(_)
        | EventContent::ToolCall(_)
        | _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn content(value: Value) -> EventContent {
        serde_json::from_value(value).unwrap()
    }

    /// The texts a composite's parts hold, a nested one's too, and the
    /// pictures of its own parts alone.
    #[test]
    fn an_sms_takes_the_text_of_every_part_and_the_pictures_of_the_outer_one() {
        let picture = |at: u8| json!({"type": "media", "url": format!("https://a.example/{at}.jpg"), "mime_type": "image/jpeg"});
        let nested = content(json!({"type": "composite", "parts": [
            {"type": "text", "body": "Look:"},
            {"type": "text", "body": ""},
            {"type": "composite", "parts": [{"type": "text", "body": "inside"}, picture(1)]},
            picture(0),
        ]}));
        assert_eq!(sms_body(&nested), "Look: inside");
        assert_eq!(
            media_urls(&nested),
            vec!["https://a.example/0.jpg".to_owned()]
        );
        let captioned = content(
            json!({"type": "media", "url": "https://a.example/c.jpg", "mime_type": "image/jpeg", "caption": "Here"}),
        );
        assert_eq!(sms_body(&captioned), "Here");
        assert_eq!(
            media_urls(&captioned),
            vec!["https://a.example/c.jpg".to_owned()]
        );
        let template = content(json!({"type": "template", "template_id": "code"}));
        assert_eq!(
            (sms_body(&template), media_urls(&template)),
            (String::new(), Vec::new())
        );
    }
}
