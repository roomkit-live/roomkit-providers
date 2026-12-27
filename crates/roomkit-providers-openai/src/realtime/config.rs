use super::Result;
use reqwest::Url;
use roomkit_realtime::ConnectOptions;
use serde_json::{Value, json};

/// Credentials, model and endpoint for an OpenAI Realtime WebSocket.
#[derive(Clone)]
pub struct OpenAiRealtimeConfig {
    pub(super) api_key: String,
    /// Model negotiated in the WebSocket handshake.
    pub model: String,
    /// Endpoint without the model query parameter.
    pub base_url: String,
}
impl OpenAiRealtimeConfig {
    /// Use the public OpenAI Realtime endpoint and the Python provider's default model.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: "gpt-realtime-2.1".into(),
            base_url: "wss://api.openai.com/v1/realtime".into(),
        }
    }
    pub(super) fn url(&self) -> Result<Url> {
        let mut url =
            roomkit_providers_client::realtime::websocket_url(&self.base_url, "OpenAI Realtime")?;
        if self.model.is_empty() || self.api_key.is_empty() {
            return Err("OpenAI Realtime requires a model and API key".into());
        }
        url.query_pairs_mut().append_pair("model", &self.model);
        Ok(url)
    }
}

pub(super) struct Settings {
    pub(super) update: Value,
    pub(super) pcm: bool,
    pub(super) detail: Option<String>,
}
impl OpenAiRealtimeConfig {
    pub(super) fn tools(&self, tools: &[Value]) -> Result<Value> {
        if roomkit_providers_client::endpoint::is_vendor_endpoint(
            Some(&self.base_url),
            &["wss://api.openai.com/v1/realtime"],
        ) {
            crate::names::OPENAI.check_names(
                tools
                    .iter()
                    .filter(|t| t.get("type").is_none_or(|v| v == "function"))
                    .map(|t| t.get("name").and_then(Value::as_str).unwrap_or_default()),
                "OpenAIRealtimeProvider",
            )?;
        }
        Ok(Value::Array(crate::live::format_tools(tools)))
    }
}

impl Settings {
    pub(super) fn new(config: &OpenAiRealtimeConfig, o: &ConnectOptions) -> Result<Self> {
        let defaults = serde_json::Map::new();
        let pc = o.provider_config.as_ref().unwrap_or(&defaults);
        let detail = detail(pc.get("image_detail"))?;
        let mut session = serde_json::Map::from_iter([
            ("type".into(), json!("realtime")),
            ("output_modalities".into(), json!(["audio"])),
            ("audio".into(), audio(o, pc)?),
        ]);
        reasoning(pc, &mut session)?;
        if let Some(tools) = o.tools.as_deref().filter(|tools| !tools.is_empty()) {
            session.insert("tools".into(), config.tools(tools)?);
        }
        if let Some(prompt) = &o.system_prompt {
            session.insert("instructions".into(), json!(prompt));
        }
        Ok(Self {
            pcm: o.input_sample_rate == 24_000,
            detail,
            update: json!({"type":"session.update","session":session}),
        })
    }
}

type Fields = serde_json::Map<String, Value>;

pub(super) fn detail(value: Option<&Value>) -> Result<Option<String>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if matches!(s.as_str(), "auto" | "high" | "low") => {
            Ok(Some(s.clone()))
        }
        _ => Err("image_detail must be auto, low or high".into()),
    }
}

pub(super) fn reasoning(pc: &Fields, session: &mut Fields) -> Result<()> {
    if let Some(effort) = pc.get("reasoning_effort").filter(|v| !v.is_null()) {
        if !matches!(
            effort.as_str(),
            Some("minimal" | "low" | "medium" | "high" | "xhigh")
        ) {
            return Err("invalid OpenAI Realtime reasoning_effort".into());
        }
        session.insert("reasoning".into(), json!({"effort":effort}));
    }
    Ok(())
}

fn audio_format(rate: u32, pc: &Fields) -> Result<Value> {
    match rate {
        24000 => Ok(json!({"type":"audio/pcm","rate":24000})),
        8000 => match pc.get("codec").map(Value::as_str) {
            None | Some(Some("pcmu")) => Ok(json!({"type":"audio/pcmu"})),
            Some(Some("pcma")) => Ok(json!({"type":"audio/pcma"})),
            _ => Err("OpenAI Realtime at 8000 Hz requires pcma or pcmu".into()),
        },
        _ => Err("OpenAI Realtime requires 24000 Hz PCM or 8000 Hz G.711".into()),
    }
}

fn copy_options(pc: &Fields, fields: &mut Fields, names: &[&str]) {
    for name in names {
        if let Some(v) = pc.get(*name).filter(|v| !v.is_null()) {
            fields.insert((*name).into(), v.clone());
        }
    }
}

fn detection(enabled: bool, pc: &Fields) -> Result<Value> {
    // Explicit null prevents automatic responses when the app owns the VAD.
    let kind = match pc.get("turn_detection_type") {
        None if enabled => "semantic_vad",
        Some(Value::Null) | None => return Ok(Value::Null),
        Some(value) => value.as_str().unwrap_or_default(),
    };
    let mut opts = Fields::from_iter([("type".into(), json!(kind))]);
    let names: &[&str] = match kind {
        "semantic_vad" => &["eagerness"],
        "server_vad" => &[
            "threshold",
            "silence_duration_ms",
            "prefix_padding_ms",
            "idle_timeout_ms",
        ],
        _ => return Err("invalid OpenAI turn_detection_type".into()),
    };
    copy_options(pc, &mut opts, names);
    copy_options(pc, &mut opts, &["interrupt_response", "create_response"]);
    Ok(opts.into())
}

fn audio(o: &ConnectOptions, pc: &Fields) -> Result<Value> {
    let mut transcription = Fields::new();
    transcription.insert(
        "model".into(),
        pc.get("stt_model")
            .cloned()
            .unwrap_or_else(|| json!("gpt-4o-transcribe")),
    );
    copy_options(pc, &mut transcription, &["language"]);
    if let Some(prompt) = pc.get("transcription_prompt").filter(|v| !v.is_null()) {
        transcription.insert("prompt".into(), prompt.clone());
    }
    let mut output = Fields::new();
    output.insert("format".into(), audio_format(o.output_sample_rate, pc)?);
    if let Some(voice) = &o.voice {
        output.insert("voice".into(), json!(voice));
    }
    copy_options(pc, &mut output, &["speed"]);
    let noise = pc
        .get("noise_reduction")
        .cloned()
        .unwrap_or_else(|| json!("far_field"));
    Ok(
        json!({"input":{"format":audio_format(o.input_sample_rate,pc)?,
        "transcription":transcription,"noise_reduction":{"type":noise},
        "turn_detection":detection(o.server_vad,pc)?},"output":output}),
    )
}

impl std::fmt::Debug for OpenAiRealtimeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiRealtimeConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl super::Service for OpenAiRealtimeConfig {
    const NAME: &'static str = "OpenAIRealtimeProvider";
    const ACCEPTS_IMAGES: bool = true;
    const SNAPSHOTS: bool = false;
    fn models() -> Vec<roomkit_ai::ModelInfo> {
        super::catalog::models()
    }
    fn voices() -> Vec<roomkit::voice::VoiceInfo> {
        super::catalog::voices()
    }
    fn key(&self) -> &str {
        &self.api_key
    }
    fn model(&self) -> &str {
        &self.model
    }
    fn url(&self) -> Result<Url> {
        self.url()
    }
    fn settings(&self, o: &ConnectOptions) -> Result<Settings> {
        Settings::new(self, o)
    }
    fn patch(&self, o: &roomkit_realtime::ReconfigureOptions) -> Result<Fields> {
        let mut patch = Fields::new();
        if let Some(prompt) = &o.system_prompt {
            patch.insert("instructions".into(), json!(prompt));
        }
        if let Some(voice) = &o.voice {
            patch.insert("audio".into(), json!({"output":{"voice":voice}}));
        }
        if let Some(tools) = &o.tools {
            patch.insert("tools".into(), self.tools(tools)?);
        }
        if let Some(pc) = &o.provider_config {
            reasoning(pc, &mut patch)?;
        }
        if !patch.is_empty() {
            patch.insert("type".into(), json!("realtime"));
        }
        Ok(patch)
    }
}
