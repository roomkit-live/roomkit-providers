//! Descriptive fields from model listings. Keep routing policy and pricing
//! separate from the untrusted metadata of a compatible endpoint.
use roomkit_ai::ModelInfo;
use serde_json::Value;

/// Common fields on chat endpoints. Leave malformed fields unset so that
/// the contract can fill them from the exact catalogue entry.
#[must_use]
pub fn model_card(id: &str, item: &Value) -> ModelInfo {
    let mut model = ModelInfo::new(id);
    model.display_name = ["display_name", "name"].iter().find_map(|key| {
        item.get(key)?
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    });
    model.context_window = ["context_window", "context_length", "max_model_len"]
        .iter()
        .find_map(|key| item.get(key).and_then(context_length));
    model.supports_vision = item
        .get("supports_vision")
        .and_then(Value::as_bool)
        .or_else(|| {
            item.pointer("/architecture/input_modalities")
                .and_then(accepts_images)
        })
        .or_else(|| item.get("input_modalities").and_then(accepts_images));
    model.deprecated = item["deprecated"].as_bool().unwrap_or_default();
    model
}

/// A positive context length in tokens.
#[must_use]
pub fn context_length(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| *n > 0)
}

/// Only a nonempty list of named input modalities describes vision support.
#[must_use]
pub fn accepts_images(value: &Value) -> Option<bool> {
    let types = value.as_array()?;
    if types.is_empty()
        || !types
            .iter()
            .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
    {
        return None;
    }
    Some(types.iter().any(|s| {
        s.as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case("image"))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit_ai::listing;
    use serde_json::json;

    #[test]
    fn new_ids_keep_metadata_without_trusting_routing_tags_or_prices() {
        let item = json!({
            "name":"Next", "max_model_len":8192, "max_tokens":123,
            "architecture":{"input_modalities":["text","image"]},
            "capabilities":["responses_only"], "pricing":{"input_per_million":1}
        });
        let model = model_card("new", &item);
        assert_eq!(model.display_name.as_deref(), Some("Next"));
        assert_eq!(model.context_window, Some(8192));
        assert_eq!(model.supports_vision, Some(true));
        assert!(model.capabilities.is_empty() && model.pricing.is_none());
    }

    #[test]
    fn malformed_fields_leave_room_for_fallback_and_false_wins() {
        let mut known = ModelInfo::new("a");
        known.context_window = Some(42);
        known.supports_vision = Some(true);
        let invalid = json!({"name":" ", "context_window":-1, "context_length":0,
            "architecture":{"input_modalities":[null]},"max_tokens":123});
        assert_eq!(model_card("b", &invalid), ModelInfo::new("b"));
        let live = model_card("a", &json!({"supports_vision":false,"context_window":"0"}));
        let listed = listing(vec![live], &[known, ModelInfo::new("offline")]);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].context_window, Some(42));
        assert_eq!(listed[0].supports_vision, Some(false));
    }
}
