//! Settings and partial updates. A provider change replaces a discriminated union.
#![expect(
    clippy::indexing_slicing,
    reason = "JSON reads return null for missing fields and writes target objects validated at setup"
)]
use super::{DeepgramAgentConfig as Config, Result};
use roomkit_realtime::{ConnectOptions, ReconfigureOptions};
use serde_json::{Value, json};

fn merge(base: &mut Value, patch: &Value) {
    if let (Some(object), Some(fields)) = (base.as_object_mut(), patch.as_object())
        && fields
            .get("type")
            .is_none_or(|kind| Some(kind) == object.get("type"))
    {
        for (key, value) in fields {
            merge(object.entry(key).or_insert(Value::Null), value);
        }
        return;
    }
    *base = patch.clone();
}

fn functions(tools: &[Value]) -> Value {
    let mut items = vec![];
    for t in tools {
        let Some(name) = t["name"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let mut item = json!({"name":name,"description":t["description"].as_str().unwrap_or_default(),
            "parameters":roomkit_ai::declared_parameters(t.get("parameters"))});
        if t["endpoint"].is_object() {
            item["endpoint"] = t["endpoint"].clone();
        }
        items.push(item);
    }
    items.into()
}

fn optional(block: &mut Value, key: &str, value: &Value) {
    if value.is_null()
        || value == ""
        || value.as_array().is_some_and(Vec::is_empty)
        || value.as_object().is_some_and(serde_json::Map::is_empty)
    {
        if let Some(obj) = block.as_object_mut() {
            obj.remove(key);
        }
    } else {
        block[key] = value.clone();
    }
}

fn patch(think: &mut Value, speak: &mut Value, pc: &Value, o: &ReconfigureOptions) {
    for (key, field) in [("think_provider", "type"), ("think_model", "model")] {
        if let Some(v) = pc.get(key) {
            think["provider"][field] = v.clone();
        }
    }
    if let Some(t) = o.temperature {
        think["provider"]["temperature"] = t.into();
    }
    for (key, field) in [
        ("think_endpoint", "endpoint"),
        ("context_length", "context_length"),
    ] {
        if let Some(v) = pc.get(key) {
            optional(think, field, v);
        }
    }
    if let Some(prompt) = &o.system_prompt {
        optional(think, "prompt", &json!(prompt));
    }
    if let Some(tools) = &o.tools {
        optional(think, "functions", &functions(tools));
    }
    if !pc["speak_provider"].is_null() {
        speak["provider"] = pc["speak_provider"].clone();
    }
    if speak["provider"]["type"] == "deepgram" {
        if let Some(voice) = &o.voice {
            speak["provider"]["model"] = json!(voice);
        } else if let Some(model) = pc.get("speak_model") {
            speak["provider"]["model"] = model.clone();
        }
        if let Some(v) = pc.get("speak_language") {
            optional(&mut speak["provider"], "language", v);
        }
    }
    if let Some(v) = pc.get("speak_endpoint") {
        optional(speak, "endpoint", v);
    }
}

fn validate(think: &Value, speak: &Value, max: Option<u64>) -> Result<()> {
    if !speak["provider"]["type"].is_string() || !think["provider"].is_object() {
        return Err("invalid Deepgram speech or reasoning provider".into());
    }
    if !think["endpoint"].is_null() {
        return Ok(());
    }
    if let (Some(limit), Some(prompt)) = (max, think["prompt"].as_str())
        && prompt.chars().count() as u64 > limit
    {
        tracing::warn!(limit, "Deepgram may truncate the managed prompt");
    }
    let Some(kind @ ("open_ai" | "anthropic" | "google")) = think["provider"]["type"].as_str()
    else {
        return Ok(());
    };
    for tool in think["functions"].as_array().into_iter().flatten() {
        let name = tool["name"].as_str().unwrap_or_default();
        let valid = if kind == "google" {
            name.as_bytes()
                .first()
                .is_some_and(|c| *c == b'_' || c.is_ascii_alphabetic())
                && roomkit_ai::some_vendor_accepts_tool_name(name)
        } else {
            name.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        };
        if name.is_empty() || name.len() > 128 || !valid {
            return Err("invalid tool name for the configured Deepgram think provider".into());
        }
    }
    Ok(())
}

#[derive(Clone)]
pub(super) struct Blocks {
    pub(super) think: Value,
    pub(super) speak: Value,
    pub(super) max: Option<u64>,
}
impl Blocks {
    pub(super) fn update(&self, o: &ReconfigureOptions) -> Result<Self> {
        let mut next = self.clone();
        let pc = json!(o.provider_config);
        patch(&mut next.think, &mut next.speak, &pc, o);
        if let Some(v) = pc.get("max_prompt_chars") {
            next.max = v.as_u64();
        }
        validate(&next.think, &next.speak, next.max)?;
        Ok(next)
    }
}

pub(super) fn build(c: &Config, o: &ConnectOptions) -> Result<(Value, Blocks)> {
    let pc = json!(o.provider_config);
    let mut listen = json!({"type":"deepgram","model":c.listen_model,"version":c.listen_version,"language":c.listen_language});
    for (key, field) in [
        ("listen_model", "model"),
        ("listen_version", "version"),
        ("listen_language", "language"),
        ("keyterms", "keyterms"),
        ("smart_format", "smart_format"),
    ] {
        if let Some(v) = pc.get(key) {
            listen[field] = v.clone();
        }
    }
    if let Some(map) = listen.as_object_mut() {
        map.retain(|_, v| !v.is_null() && v != "");
    }
    let mut think = json!({"provider":{"type":c.think_provider,"model":c.think_model}});
    let mut speak = json!({"provider":{"type":"deepgram","model":c.speak_model}});
    optional(&mut speak["provider"], "language", &json!(c.speak_language));
    optional(&mut speak, "endpoint", &json!(c.speak_endpoint));
    let patch_options = ReconfigureOptions {
        system_prompt: o.system_prompt.clone(),
        voice: o.voice.clone(),
        tools: o.tools.clone(),
        temperature: o.temperature,
        provider_config: None,
    };
    patch(&mut think, &mut speak, &pc, &patch_options);
    if let Some(custom) = pc
        .get("speak_provider")
        .cloned()
        .unwrap_or_else(|| json!(c.speak_provider))
        .as_object()
    {
        speak["provider"] = Value::Object(custom.clone());
    }
    let mut setup = json!({"type":"Settings","audio":{
        "input":{"encoding":pc["input_encoding"].as_str().unwrap_or("linear16"),"sample_rate":o.input_sample_rate},
        "output":{"encoding":pc["output_encoding"].as_str().unwrap_or("linear16"),"sample_rate":o.output_sample_rate,"container":pc["output_container"].as_str().unwrap_or("none")}
    },"agent":{"listen":{"provider":listen},"think":think,"speak":speak}});
    optional(
        &mut setup["audio"]["output"],
        "bitrate",
        &pc["output_bitrate"],
    );
    optional(&mut setup, "tags", &pc["tags"]);
    optional(
        &mut setup["agent"],
        "greeting",
        pc.get("greeting").unwrap_or(&json!(c.greeting)),
    );
    if pc["settings"].is_object() {
        merge(&mut setup, &pc["settings"]);
    }
    let blocks = Blocks {
        think: setup["agent"]["think"].clone(),
        speak: setup["agent"]["speak"].clone(),
        max: pc
            .get("max_prompt_chars")
            .map_or(c.max_prompt_chars, Value::as_u64),
    };
    validate(&blocks.think, &blocks.speak, blocks.max)?;
    Ok((setup, blocks))
}
