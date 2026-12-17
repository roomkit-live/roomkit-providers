//! Live Interactions uses lower-case JSON Schema and typed history steps.
use super::super::{GeminiLiveConfig, Result, Settings, config::function_name, lock};
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit_realtime::{ConnectOptions, InjectImageOptions, ReconfigureOptions};
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::time::Instant;

fn functions(tools: &[Value]) -> Result<Vec<Value>> {
    tools
        .iter()
        .map(|tool| {
            let name = function_name(tool)?;
            let description = tool
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default();
            Ok(json!({
                "type": "function",
                "name": name,
                "description": description,
                "parameters": roomkit_ai::declared_parameters(tool.get("parameters")),
            }))
        })
        .collect()
}

fn history(options: &ConnectOptions) -> Vec<Value> {
    options
        .provider_config
        .as_ref()
        .and_then(|pc| pc.get("history"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|message| {
            let kind = match message.get("role")?.as_str()? {
                "user" => "user_input",
                "assistant" => "model_output",
                _ => return None,
            };
            let text = message.get("text")?.as_str()?.trim();
            (!text.is_empty()).then(|| json!({"type":kind,"content":[{"type":"text","text":text}]}))
        })
        .collect()
}

pub(super) fn create(config: &GeminiLiveConfig, options: &ConnectOptions) -> Result<Value> {
    if options.input_sample_rate != 16_000 || options.output_sample_rate != 24_000 {
        return Err("Gemini Live Duplex requires 16000 Hz input and 24000 Hz output".into());
    }
    if !options.server_vad {
        return Err("Gemini Live Duplex requires automatic turn detection".into());
    }
    let mut generation = Map::from_iter([(
        "audio_config".into(),
        json!({"input_stream":"audio/pcm;rate=16000"}),
    )]);
    if let Some(voice) = &options.voice {
        generation.insert("speech_config".into(), json!([{"voice":voice}]));
    }
    if let Some(value) = options
        .provider_config
        .as_ref()
        .and_then(|pc| pc.get("thinking_level"))
    {
        let level = value.as_str().unwrap_or_default().to_ascii_lowercase();
        if !matches!(level.as_str(), "low" | "medium" | "high") {
            return Err("Gemini Live Duplex thinking_level must be low, medium or high".into());
        }
        generation.insert("thinking_level".into(), level.into());
    }
    if let Some(temperature) = options.temperature {
        if !(0.0..=2.0).contains(&temperature) {
            return Err("Gemini Live temperature must be between 0 and 2".into());
        }
        generation.insert("temperature".into(), json!(temperature));
    }
    let mut event = Map::from_iter([
        ("event_type".into(), json!("interaction.create")),
        ("model".into(), json!(config.model_id())),
        ("store".into(), json!(false)),
        ("generation_config".into(), generation.into()),
    ]);
    if let Some(prompt) = &options.system_prompt {
        event.insert("system_instruction".into(), json!(prompt));
    }
    if let Some(tools) = options.tools.as_deref().filter(|tools| !tools.is_empty()) {
        event.insert("tools".into(), Value::Array(functions(tools)?));
    }
    let steps = history(options);
    if !steps.is_empty() {
        event.insert("input".into(), Value::Array(steps));
        event.insert("input_mode".into(), json!("silent"));
    }
    Ok(event.into())
}

pub(in crate::live) fn update(options: &ReconfigureOptions) -> Result<Option<Value>> {
    if options.system_prompt.is_some()
        || options.voice.is_some()
        || options.temperature.is_some()
        || options
            .provider_config
            .as_ref()
            .is_some_and(|pc| !pc.is_empty())
    {
        return Err("Gemini Live Duplex only supports updating custom tools during a call".into());
    }
    options
        .tools
        .as_deref()
        .map(|tools| Ok(json!({"event_type":"interaction.update","tools":functions(tools)?})))
        .transpose()
}

pub(in crate::live) fn audio(pcm: &[u8]) -> Value {
    json!({"event_type":"input.audio.append","data":STANDARD.encode(pcm)})
}

pub(in crate::live) fn video(
    settings: &Settings,
    image: &[u8],
    options: &InjectImageOptions,
) -> Result<Value> {
    if options.mime_type != "image/jpeg" || !options.prompt.trim().is_empty() || !options.silent {
        return Err(
            "Gemini Live Duplex accepts only silent JPEG video frames without a text prompt".into(),
        );
    }
    let mut last = lock(&settings.last_video);
    let now = Instant::now();
    if last.is_some_and(|t| now.duration_since(t) < Duration::from_secs(1)) {
        return Err("Gemini Live Duplex accepts at most one video frame per second".into());
    }
    *last = Some(now);
    drop(last);
    Ok(
        json!({"event_type":"input.video.append","mime_type":"image/jpeg","data":STANDARD.encode(image)}),
    )
}
