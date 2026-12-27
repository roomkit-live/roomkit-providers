//! Grok speaks the same event protocol with flat settings and evolving input text.
use super::{Result, Service, Settings, XAIRealtimeProvider};
use roomkit::voice::VoiceInfo;
use roomkit_ai::ModelInfo;
use roomkit_providers_client::realtime::{Event, websocket_url};
use roomkit_realtime::{ConnectOptions, ReconfigureOptions, TranscriptionRole::User};
use serde_json::{Value, json};
type Fields = serde_json::Map<String, Value>;

/// xAI Realtime credentials, endpoint and session defaults.
#[derive(Clone)]
pub struct XaiRealtimeConfig {
    api_key: String,
    /// Speech model shown to the application.
    pub model: String,
    /// Complete WebSocket URL. No model query is appended.
    pub base_url: String,
    /// Built-in or custom voice ID.
    pub voice: String,
    /// Input transcription model.
    pub transcription_model: String,
}

impl XaiRealtimeConfig {
    /// Use the public Grok Realtime service and Eve voice.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: "grok-2-audio".into(),
            base_url: "wss://api.x.ai/v1/realtime".into(),
            voice: "eve".into(),
            transcription_model: "grok-2-audio".into(),
        }
    }
}
impl XAIRealtimeProvider {
    /// Build a Grok speech provider without opening the WebSocket.
    ///
    /// # Errors
    /// Rejects missing credentials, models, voice or an invalid endpoint.
    pub fn new(config: XaiRealtimeConfig) -> Result<Self> {
        config.url()?;
        Ok(Self::configured(config))
    }
}

fn fields(
    prompt: Option<&str>,
    voice: Option<&str>,
    tools: Option<&[Value]>,
    temperature: Option<f64>,
) -> Fields {
    let mut fields = Fields::new();
    if let Some(prompt) = prompt {
        fields.insert("instructions".into(), json!(prompt));
    }
    if let Some(voice) = voice {
        fields.insert("voice".into(), json!(voice));
    }
    if let Some(temperature) = temperature {
        fields.insert("temperature".into(), json!(temperature));
    }
    if let Some(tools) = tools {
        fields.insert(
            "tools".into(),
            Value::Array(crate::live::format_tools(tools)),
        );
    }
    fields
}

impl Service for XaiRealtimeConfig {
    const NAME: &'static str = "XAIRealtimeProvider";
    const ACCEPTS_IMAGES: bool = false;
    const SNAPSHOTS: bool = true;
    fn models() -> Vec<ModelInfo> {
        vec![ModelInfo {
            display_name: Some("Grok 2 Audio".into()),
            supports_vision: Some(false),
            ..ModelInfo::new("grok-2-audio")
        }]
    }
    fn voices() -> Vec<VoiceInfo> {
        [
            ("eve", "Eve", "female", "Energetic, upbeat (default)"),
            ("ara", "Ara", "female", "Warm, friendly, conversational"),
            ("rex", "Rex", "male", "Confident, clear, professional"),
            ("sal", "Sal", "neutral", "Smooth, balanced, versatile"),
            ("leo", "Leo", "male", "Authoritative, decisive"),
        ]
        .into_iter()
        .map(|(id, name, gender, description)| VoiceInfo {
            name: Some(name.into()),
            gender: Some(gender.into()),
            description: Some(description.into()),
            ..VoiceInfo::new(id)
        })
        .collect()
    }
    fn key(&self) -> &str {
        &self.api_key
    }
    fn model(&self) -> &str {
        &self.model
    }
    fn url(&self) -> Result<reqwest::Url> {
        if [
            &self.api_key,
            &self.model,
            &self.voice,
            &self.transcription_model,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
        {
            return Err("xAI Realtime requires an API key, a voice and model IDs".into());
        }
        websocket_url(&self.base_url, "xAI Realtime")
    }
    fn settings(&self, o: &ConnectOptions) -> Result<Settings> {
        let empty = Fields::new();
        let pc = o.provider_config.as_ref().unwrap_or(&empty);
        let mut session = fields(
            o.system_prompt.as_deref(),
            Some(o.voice.as_deref().unwrap_or(&self.voice)),
            o.tools.as_deref().filter(|v| !v.is_empty()),
            o.temperature,
        );
        if o.server_vad {
            let mut detection = Fields::new();
            detection.insert(
                "type".into(),
                pc.get("turn_detection_type")
                    .cloned()
                    .unwrap_or_else(|| json!("server_vad")),
            );
            for key in ["threshold", "silence_duration_ms", "prefix_padding_ms"] {
                if let Some(value) = pc.get(key).filter(|value| !value.is_null()) {
                    detection.insert(key.into(), value.clone());
                }
            }
            session.insert("turn_detection".into(), detection.into());
        }
        let transcription = pc
            .get("transcription_model")
            .and_then(Value::as_str)
            .unwrap_or(&self.transcription_model);
        session.insert(
            "input_audio_transcription".into(),
            json!({"model":transcription}),
        );
        let kind = pc
            .get("audio_format_type")
            .and_then(Value::as_str)
            .unwrap_or("audio/pcm");
        let audio = |key: &str, rate: u32| json!({"format":{"type":kind,"rate":pc.get(key).cloned().unwrap_or_else(||json!(rate))}});
        session.insert("audio".into(),json!({"input":audio("input_audio_rate",o.input_sample_rate),"output":audio("output_audio_rate",o.output_sample_rate)}));
        session.insert(
            "modalities".into(),
            pc.get("modalities")
                .cloned()
                .unwrap_or_else(|| json!(["text", "audio"])),
        );
        Ok(Settings {
            detail: None,
            pcm: kind == "audio/pcm",
            update: json!({"type":"session.update","session":session}),
        })
    }
    fn patch(&self, o: &ReconfigureOptions) -> Result<Fields> {
        Ok(fields(
            o.system_prompt.as_deref(),
            o.voice.as_deref(),
            o.tools.as_deref(),
            o.temperature,
        ))
    }
}

/// Each "completed" notification is still a snapshot until the item
/// changes, the assistant answers, or the session closes.
#[derive(Default)]
pub(super) struct Snapshots {
    item: String,
    text: String,
}
impl Snapshots {
    pub(super) fn finish(&mut self) -> Option<Event> {
        (!self.text.is_empty())
            .then(|| Event::Transcript(User, std::mem::take(&mut self.text), true))
    }
    pub(super) fn receive(&mut self, value: &Value) -> Option<Vec<Event>> {
        if value["type"] != "conversation.item.input_audio_transcription.completed" {
            return None;
        }
        let mut events = Vec::new();
        let item = value["item_id"].as_str().unwrap_or_default();
        let text = value["transcript"].as_str().unwrap_or_default();
        if !text.is_empty() {
            if item != self.item {
                events.extend(self.finish());
                item.clone_into(&mut self.item);
            }
            if text != self.text {
                // Corrections replace the earlier snapshot on the final callback.
                let delta = text.strip_prefix(&self.text).unwrap_or(text);
                events.push(Event::Transcript(User, delta.into(), false));
                text.clone_into(&mut self.text);
            }
        }
        Some(events)
    }
}

impl std::fmt::Debug for XaiRealtimeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("XaiRealtimeConfig").finish_non_exhaustive()
    }
}
