use crate::Result;
use roomkit::model::Metadata;
use roomkit_providers_client::realtime::websocket_url;
use roomkit_realtime::{ConnectOptions, ReconfigureOptions};
use serde::Deserialize;
use serde_json::{Value, json};

/// Credentials and service selection. Each connection starts a fresh conversation.
#[derive(Clone)]
pub struct FishAudioRealtimeConfig {
    pub(crate) api_key: String,
    pub(crate) local: bool,
    /// Model negotiated during the WebSocket upgrade.
    pub model: String,
    /// WebSocket endpoint without a model query parameter.
    pub base_url: String,
    /// Default spoken language, for example `fr-CA`. Absent means automatic.
    pub language: Option<String>,
}

impl std::fmt::Debug for FishAudioRealtimeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FishAudioRealtimeConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl FishAudioRealtimeConfig {
    /// Select the hosted Realtime-1 Mini service.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            local: false,
            model: "realtime-1-mini".into(),
            base_url: "wss://api.fish.audio/v1/realtime".into(),
            language: None,
        }
    }

    /// Use the open-weight `fish_duplex` server on loopback without credentials.
    /// It expects 24 kHz PCM in both directions and automatic turns.
    pub fn local(port: u16) -> Self {
        Self {
            local: true,
            base_url: format!("ws://127.0.0.1:{port}/v1/realtime"),
            ..Self::new("")
        }
    }

    pub(crate) fn url(&self) -> Result<String> {
        let mut url = websocket_url(&self.base_url, "Fish Audio")?;
        if self.local {
            if url.scheme() != "ws"
                || url.host_str() != Some("127.0.0.1")
                || url.path() != "/v1/realtime"
                || url.query().is_some()
                || url.fragment().is_some()
                || self.language.is_some()
                || self.model != "realtime-1-mini"
            {
                return Err(
                    "Fish local requires its unmodified loopback endpoint and model".into(),
                );
            }
            return Ok(url.into());
        }
        if self.api_key.trim().is_empty() || self.model.trim().is_empty() {
            return Err("Fish Audio requires an API key and model".into());
        }
        if url.fragment().is_some() || url.query_pairs().any(|(key, _)| key == "model") {
            return Err("set the Fish Audio model separately and omit URL fragments".into());
        }
        if let Some(language) = &self.language {
            check_language(language)?;
        }
        url.query_pairs_mut().append_pair("model", &self.model);
        Ok(url.into())
    }
}

fn check_language(tag: &str) -> Result<()> {
    if tag.len() > 35
        || tag
            .split('-')
            .any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric()))
        || !tag.split('-').next().is_some_and(|base| {
            (2..=8).contains(&base.len()) && base.bytes().all(|b| b.is_ascii_alphabetic())
        })
    {
        return Err("expected a Fish Audio language tag or auto".into());
    }
    Ok(())
}

#[derive(Default, Deserialize)]
struct Settings {
    language: Option<String>,
    thinking: Option<bool>,
    audio_lead_ms: Option<u16>,
    no_backchannel: Option<bool>,
    transcription: Option<bool>,
    transcription_language: Option<String>,
    eagerness: Option<String>,
}

impl Settings {
    fn parse(config: Option<&Metadata>) -> Result<Self> {
        let settings: Self = match config {
            Some(values) => serde_json::from_value(Value::Object(values.clone()))
                .map_err(|_| "invalid Fish Audio provider_config")?,
            None => Self::default(),
        };
        if let Some(tag) = &settings.language {
            check_language(tag)?;
        }
        if settings
            .transcription_language
            .as_ref()
            .is_some_and(|l| l.len() != 2 || !l.bytes().all(|b| b.is_ascii_alphabetic()))
        {
            return Err("transcription_language must be a two-letter language code".into());
        }
        if settings.audio_lead_ms.is_some_and(|ms| ms > 500) {
            return Err("audio_lead_ms must be between 0 and 500".into());
        }
        if let Some(e) = &settings.eagerness
            && !matches!(e.as_str(), "low" | "auto" | "medium" | "high")
        {
            return Err("invalid semantic VAD eagerness".into());
        }
        Ok(settings)
    }
}

fn tools(values: &[Value]) -> Result<Vec<Value>> {
    values
        .iter()
        .map(|tool| {
            if tool.get("type").is_some_and(|t| t != "function") {
                return Err("Fish Audio supports only function tools".into());
            }
            let name = tool["name"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or("Fish Audio requires a function name")?;
            Ok(json!({"type":"function","name":name,
                "description":tool["description"].as_str().unwrap_or_default(),
                "parameters":roomkit_ai::declared_parameters(tool.get("parameters"))
            }))
        })
        .collect()
}

pub(crate) fn initial(config: &FishAudioRealtimeConfig, o: &ConnectOptions) -> Result<Value> {
    let mut settings = Settings::parse(o.provider_config.as_ref())?;
    if config.local {
        if !o.server_vad
            || o.input_sample_rate != 24000
            || o.output_sample_rate != 24000
            || o.voice.is_some()
            || o.provider_config.as_ref().is_some_and(|v| !v.is_empty())
        {
            return Err(
                "Fish local requires automatic turns, 24 kHz PCM and server voice settings".into(),
            );
        }
        settings.transcription = Some(false);
    }
    settings.language = settings.language.or_else(|| config.language.clone());
    update(o, &settings, Some(o.server_vad))
}

pub(crate) fn patch(o: &ReconfigureOptions, server_vad: bool) -> Result<Value> {
    let settings = Settings::parse(o.provider_config.as_ref())?;
    if settings.no_backchannel.is_some() {
        return Err("no_backchannel is fixed at session start".into());
    }
    if settings.eagerness.is_some() && !server_vad {
        return Err("eagerness requires server VAD".into());
    }
    update(&o.into(), &settings, None)
}

#[expect(
    clippy::indexing_slicing,
    reason = "All mutable JSON objects originate here."
)]
fn update(o: &ConnectOptions, settings: &Settings, start: Option<bool>) -> Result<Value> {
    let mut session = json!({"type":"realtime"});
    let mut input = json!({});
    let mut output = json!({});
    if let Some(vad) = start {
        for rate in [o.input_sample_rate, o.output_sample_rate] {
            if !(8000..=48000).contains(&rate) {
                return Err("Fish Audio PCM rates must be between 8000 and 48000 Hz".into());
            }
        }
        input["format"] = json!({"type":"audio/pcm","rate":o.input_sample_rate});
        output["format"] = json!({"type":"audio/pcm","rate":o.output_sample_rate});
        session["output_modalities"] = json!(["audio"]);
        if !vad {
            input["turn_detection"] = Value::Null;
        }
    }
    if start == Some(true) || (start.is_none() && settings.eagerness.is_some()) {
        input["turn_detection"] = json!({"type":"semantic_vad",
            "eagerness":settings.eagerness.as_deref().unwrap_or("auto"),
            "create_response":true,"interrupt_response":true});
    }
    if start.is_some()
        || settings.transcription.is_some()
        || settings.transcription_language.is_some()
    {
        input["transcription"] = match (settings.transcription, &settings.transcription_language) {
            (Some(false), _) => Value::Null,
            (_, Some(lang)) => json!({"language":lang}),
            _ => json!({}),
        };
    }
    if let Some(voice) = &o.voice {
        if voice.len() != 32
            || !voice
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err("use a 32-character lowercase hexadecimal Fish Audio voice ID".into());
        }
        output["voice"] = json!(voice);
    }
    if input != json!({}) {
        session["audio"]["input"] = input;
    }
    if output != json!({}) {
        session["audio"]["output"] = output;
    }
    if let Some(prompt) = &o.system_prompt {
        session["instructions"] = json!(prompt);
    }
    if let Some(list) = &o.tools {
        session["tools"] = json!(tools(list)?);
    }
    for (key, value) in [
        ("language", json!(settings.language)),
        ("thinking", json!(settings.thinking)),
        ("audio_lead_ms", json!(settings.audio_lead_ms)),
        ("no_backchannel", json!(settings.no_backchannel)),
    ] {
        if !value.is_null() {
            session["fish"][key] = value;
        }
    }
    let update = json!({"type":"session.update","session":session});
    check_size(&update)?;
    Ok(update)
}

// Fish echoes these items in server events capped at 240 KiB.
pub(crate) fn check_size(value: &Value) -> Result<()> {
    if serde_json::to_vec(value)?.len() > 240 * 1024 {
        return Err("Fish Audio event exceeds 240 KiB".into());
    }
    Ok(())
}
