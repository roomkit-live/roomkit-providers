//! Per-message usage, shared by the session snapshot and its observers.
use roomkit::model::Metadata;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn report(meta: &Metadata, live_1: bool) -> Metadata {
    let tokens = |field: &str| meta.get(field).and_then(Value::as_u64).unwrap_or_default();
    // Realtime totals include the cached share of the prompt and the
    // reasoning share of the output (RoomKit RFC §12.4.2).
    let output = tokens("responseTokenCount").saturating_add(tokens("thoughtsTokenCount"));
    let mut usage = Metadata::from_iter([
        ("input_tokens".into(), json!(tokens("promptTokenCount"))),
        ("output_tokens".into(), json!(output)),
    ]);
    if !live_1 {
        return usage;
    }
    for (field, name) in [
        ("cachedContentTokenCount", "cached_content_token_count"),
        ("thoughtsTokenCount", "thoughts_token_count"),
        ("toolUsePromptTokenCount", "tool_use_prompt_token_count"),
        ("totalTokenCount", "total_token_count"),
    ] {
        let count = tokens(field);
        if count > 0 {
            usage.insert(name.into(), json!(count));
        }
    }
    for (field, name) in [
        ("promptTokensDetails", "prompt_tokens_details"),
        ("cacheTokensDetails", "cache_tokens_details"),
        ("responseTokensDetails", "response_tokens_details"),
        (
            "toolUsePromptTokensDetails",
            "tool_use_prompt_tokens_details",
        ),
    ] {
        let Some(entries) = meta.get(field).and_then(Value::as_array) else {
            continue;
        };
        let mut counts = BTreeMap::<&str, u64>::new();
        for entry in entries {
            if let (Some(modality), Some(count)) = (
                entry.get("modality").and_then(Value::as_str),
                entry.get("tokenCount").and_then(Value::as_u64),
            ) {
                let total = counts.entry(modality).or_default();
                *total = total.saturating_add(count);
            }
        }
        if !counts.is_empty() {
            usage.insert(name.into(), json!(counts));
        }
    }
    usage
}
