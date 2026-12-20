//! Mistral's offline catalogue and the account-specific cards from /v1/models.

use std::sync::LazyLock;

use roomkit_ai::ModelInfo;
use roomkit_providers_client::catalogue;
use serde_json::Value;

const CATALOGUE: &str = include_str!("../catalog/models.json");

static MODELS: LazyLock<Vec<ModelInfo>> = LazyLock::new(|| read().unwrap_or_default());

fn read() -> serde_json::Result<Vec<ModelInfo>> {
    let mut models = catalogue::read(CATALOGUE)?;
    // The SDK snapshot supplies the model cards. Add the routing metadata
    // used by the native client only for these exact Mistral 5 IDs.
    for card in &mut models {
        if matches!(
            card.id.as_str(),
            "mistral-5-nano" | "mistral-5-0-nano" | "mistral-5-flash" | "mistral-5-0-flash"
        ) {
            for tag in [
                "tools",
                "structured_outputs",
                "thinking",
                "reasoning_floor_low",
            ] {
                if !catalogue::tagged(Some(card), tag) {
                    card.capabilities.push(tag.into());
                }
            }
        }
    }
    Ok(models)
}

/// The curated catalogue.
pub(crate) fn models() -> &'static [ModelInfo] {
    &MODELS
}

/// Preserve the account's model IDs and order. A card can be partial,
/// including for a fine-tune or a model released after this build.
pub(crate) fn listed(page: &Value) -> Option<Vec<ModelInfo>> {
    let Some(data) = page.get("data").filter(|data| !data.is_null()) else {
        return Some(Vec::new());
    };
    let models = data.as_array()?.iter().filter_map(|item| {
        let id = item
            .get("id")?
            .as_str()
            .filter(|id| !id.trim().is_empty())?;
        let mut model = catalogue::model_card(id, item);
        model.context_window =
            catalogue::context_length(&item["max_context_length"]).or(model.context_window);
        let caps = &item["capabilities"];
        model.supports_vision = caps["vision"].as_bool().or(model.supports_vision);
        // Only expose public features. Internal routing tags such as the
        // reasoning floor belong exclusively to the local catalogue.
        let known = catalogue::entry(models(), id);
        for (field, tag) in [
            ("function_calling", "tools"),
            ("structured_outputs", "structured_outputs"),
            ("reasoning", "thinking"),
        ] {
            let supported = caps.get(field).and_then(Value::as_bool);
            if supported.unwrap_or_else(|| catalogue::tagged(known, tag)) {
                model.capabilities.push(tag.into());
            }
        }
        Some(model)
    });
    Some(models.collect())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn latest_uses_the_same_card_as_large_4() {
        let mut large = catalogue::entry(models(), "mistral-large-4")
            .unwrap()
            .clone();
        large.id = "mistral-large-latest".into();
        assert_eq!(catalogue::entry(models(), &large.id), Some(&large));
    }

    #[test]
    fn mistral_5_and_versioned_names_have_the_same_verified_metadata() {
        let all = read().unwrap();
        for (family, input, output, cached) in
            [("nano", 0.105, 0.30, 0.0125), ("flash", 0.21, 0.60, 0.025)]
        {
            let id = format!("mistral-5-{family}");
            let mut card = catalogue::entry(&all, &id).unwrap().clone();
            assert_eq!(card.context_window, Some(1_048_576));
            assert_eq!(card.supports_vision, Some(true));
            assert!(catalogue::tagged(Some(&card), "tools"));
            let price = card.pricing.as_ref().unwrap();
            assert_eq!(
                (
                    price.input_per_million,
                    price.output_per_million,
                    price.cache_read_per_million
                ),
                (input, output, Some(cached))
            );
            card.id = format!("mistral-5-0-{family}");
            assert_eq!(catalogue::entry(&all, &card.id), Some(&card));
        }
        let ids: std::collections::HashSet<_> = all.iter().map(|m| &m.id).collect();
        assert_eq!(ids.len(), all.len());
    }

    #[test]
    fn live_metadata_takes_precedence_without_adding_unavailable_ids() {
        let page = json!({"data":[
            {"id":"future","name":"Future","max_context_length":65536,
             "capabilities":{"vision":true,"function_calling":true}},
            {"id":"mistral-5-flash","max_context_length":8192,
             "capabilities":{"vision":false,"function_calling":false}},
            {"id":"mistral-5-nano","max_context_length":0}
        ]});
        let live = roomkit_ai::listing(listed(&page).unwrap(), models());
        assert_eq!(live.len(), 3);
        assert_eq!(live[0].display_name.as_deref(), Some("Future"));
        assert_eq!(live[0].context_window, Some(65536));
        assert_eq!(live[0].capabilities, ["tools"]);
        assert!(live[0].pricing.is_none());
        assert_eq!(live[1].supports_vision, Some(false));
        assert_eq!(live[1].capabilities, ["structured_outputs", "thinking"]);
        assert_eq!(
            live[2].capabilities,
            ["tools", "structured_outputs", "thinking"]
        );
        assert_eq!(live[1].context_window, Some(8192));
        assert!(live[1].pricing.is_some());
        assert_eq!(live[2].context_window, Some(1_048_576));
    }

    #[test]
    fn the_catalogue_reads_whole() {
        let whole = read().unwrap();
        assert_eq!(whole.len(), models().len());
        assert!(whole.len() >= 14);
        assert!(whole.iter().all(|model| !model.id.is_empty()));
    }

    #[test]
    fn a_listing_names_each_model_by_its_id() {
        let page = json!({"data": [{"id": "a"}, {"id": ""}, {"name": "b"}, {"id": "c"}]});
        let ids: Vec<String> = listed(&page).unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["a", "c"]);
        assert_eq!(listed(&json!({})).unwrap().len(), 0);
        assert_eq!(listed(&json!({"data": null})).unwrap().len(), 0);
        assert!(listed(&json!({"data": "x"})).is_none());
    }
}
