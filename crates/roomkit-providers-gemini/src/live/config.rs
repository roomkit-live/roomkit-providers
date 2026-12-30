use super::Result;
use roomkit_providers_client::realtime::websocket_url;
use roomkit_realtime::{ConnectOptions, ReconfigureOptions};
use serde_json::{Map, Value, json};
use std::fmt;

const BIDI: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
const INTERACTIONS: &str = "wss://generativelanguage.googleapis.com/v1beta/interactions/live";

/// Server credentials and endpoint for Gemini Live on the Developer API.
#[derive(Clone)]
pub struct GeminiLiveConfig {
    pub(super) api_key: String,
    /// Model ID, such as `gemini-live-1`, optionally prefixed with `models/`.
    pub model: String,
    /// Complete WebSocket endpoint. The default follows the selected model.
    pub base_url: String,
    /// Open a separately metered Gemini Transcribe session for microphone captions.
    /// Duplex uses its built-in transcripts and never opens this extra socket.
    pub live_captions: bool,
}

impl GeminiLiveConfig {
    /// Select Gemini 4 Live on Google's public endpoint.
    ///
    /// `api_key` is an API key, or the `name` of a short-lived token that a
    /// server made for the device that connects.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: "gemini-4-live".into(),
            live_captions: false,
            base_url: BIDI.into(),
        }
    }

    pub(super) fn diagnostic(&self, message: &str) -> String {
        roomkit_providers_client::Secrets::of([self.api_key.clone()]).clean(message, 512)
    }

    pub(super) fn model_id(&self) -> &str {
        self.model.strip_prefix("models/").unwrap_or(&self.model)
    }

    pub(super) fn is_live_1(&self) -> bool {
        self.model_id() == "gemini-live-1"
    }

    /// Whether this model uses full-duplex audio on Live Interactions.
    pub fn is_duplex(&self) -> bool {
        self.model_id() == "gemini-live-duplex-1"
    }

    pub(super) fn url(&self) -> Result<reqwest::Url> {
        let model = self.model_id();
        if self.api_key.trim().is_empty() || model.trim().is_empty() || model.contains('/') {
            return Err("Gemini Live requires an API key and model ID".into());
        }
        let url = if self.is_duplex() && self.base_url == BIDI {
            INTERACTIONS
        } else {
            &self.base_url
        };
        websocket_url(url, "Gemini Live")
    }

    pub(super) fn setup(&self, options: &ConnectOptions) -> Result<Value> {
        if options.output_sample_rate != 24_000 || options.input_sample_rate == 0 {
            return Err("Gemini Live requires a positive input rate and 24000 Hz output".into());
        }
        let mut generation = Map::from_iter([("responseModalities".into(), json!(["AUDIO"]))]);
        if let Some(voice) = &options.voice {
            generation.insert(
                "speechConfig".into(),
                json!({"voiceConfig":{"prebuiltVoiceConfig":{"voiceName":voice}}}),
            );
        }
        if let Some(temperature) = options.temperature {
            if !(0.0..=2.0).contains(&temperature) {
                return Err("Gemini Live temperature must be between 0 and 2".into());
            }
            generation.insert("temperature".into(), json!(temperature));
        }
        if let Some(value) = options
            .provider_config
            .as_ref()
            .and_then(|pc| pc.get("thinking_level"))
        {
            let level = value.as_str().unwrap_or_default().to_ascii_uppercase();
            if !matches!(level.as_str(), "MINIMAL" | "LOW" | "MEDIUM" | "HIGH") {
                return Err(
                    "Gemini Live thinking_level must be minimal, low, medium or high".into(),
                );
            }
            generation.insert("thinkingConfig".into(), json!({"thinkingLevel":level}));
        }
        let mut setup = context(
            options.system_prompt.as_deref(),
            options.tools.as_deref(),
            false,
        )?;
        setup.insert("model".into(), json!(format!("models/{}", self.model_id())));
        setup.insert("generationConfig".into(), generation.into());
        let input = realtime_input(options);
        if !input.is_empty() {
            setup.insert("realtimeInputConfig".into(), input.into());
        }
        setup.insert("inputAudioTranscription".into(), json!({}));
        setup.insert("outputAudioTranscription".into(), json!({}));
        // Resume across socket rotations and compress long conversations.
        setup.insert("sessionResumption".into(), json!({}));
        setup.insert(
            "contextWindowCompression".into(),
            json!({"slidingWindow":{}}),
        );
        Ok(json!({"setup":setup}))
    }
}

impl fmt::Debug for GeminiLiveConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeminiLiveConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

fn realtime_input(options: &ConnectOptions) -> Map<String, Value> {
    let mut input = Map::new();
    let pc = options.provider_config.as_ref();
    let automatic = if options.server_vad {
        pc.and_then(activity_detection)
    } else {
        Some(json!({"disabled":true}))
    };
    if let Some(activity) = automatic {
        input.insert("automaticActivityDetection".into(), activity);
    }
    if let Some(pc) = pc {
        if pc.get("no_interruption").and_then(Value::as_bool) == Some(true) {
            input.insert("activityHandling".into(), json!("NO_INTERRUPTION"));
        }
        if let Some(coverage) = pc.get("turn_coverage").and_then(Value::as_str) {
            input.insert("turnCoverage".into(), json!(coverage));
        }
    }
    input
}

fn activity_detection(pc: &Map<String, Value>) -> Option<Value> {
    let mut fields = Map::new();
    for (key, wire) in [
        ("start_of_speech_sensitivity", "startOfSpeechSensitivity"),
        ("end_of_speech_sensitivity", "endOfSpeechSensitivity"),
        ("prefix_padding_ms", "prefixPaddingMs"),
        ("silence_duration_ms", "silenceDurationMs"),
    ] {
        if let Some(value) = pc.get(key).filter(|v| !v.is_null()) {
            fields.insert(wire.into(), value.clone());
        }
    }
    (!fields.is_empty()).then_some(Value::Object(fields))
}

fn context(
    prompt: Option<&str>,
    tools: Option<&[Value]>,
    update: bool,
) -> Result<Map<String, Value>> {
    let mut body = Map::new();
    if let Some(prompt) = prompt {
        body.insert(
            "systemInstruction".into(),
            json!({"parts":[{"text":prompt}]}),
        );
    }
    if let Some(tools) = tools.filter(|tools| update || !tools.is_empty()) {
        let declarations = tools.iter().map(declaration).collect::<Result<Vec<_>>>()?;
        let tools = if declarations.is_empty() {
            json!([])
        } else {
            json!([{"functionDeclarations":declarations}])
        };
        body.insert(
            "tools".into(),
            if update {
                json!({"tools":tools})
            } else {
                tools
            },
        );
    }
    Ok(body)
}

pub(super) fn function_name(tool: &Value) -> Result<&str> {
    tool.get("name")
        .and_then(Value::as_str)
        .filter(|name| crate::names::accepted(name))
        .ok_or_else(|| "invalid Gemini Live function name".into())
}

fn declaration(tool: &Value) -> Result<Value> {
    let name = function_name(tool)?;
    let parameters = roomkit_ai::declared_parameters(tool.get("parameters"));
    Ok(
        json!({"name":name, "description":tool.get("description").and_then(Value::as_str).unwrap_or_default(),
        "parameters":crate::request::schema::declared(&parameters)}),
    )
}

pub(super) fn update(options: &ReconfigureOptions) -> Result<Option<Value>> {
    if options.voice.is_some()
        || options.temperature.is_some()
        || options
            .provider_config
            .as_ref()
            .is_some_and(|pc| !pc.is_empty())
    {
        return Err(
            "only system instructions and tools can be updated during a Gemini Live session".into(),
        );
    }
    let body = context(
        options.system_prompt.as_deref(),
        options.tools.as_deref(),
        true,
    )?;
    Ok((!body.is_empty()).then(|| json!({"contextUpdate":body})))
}

#[test]
fn default_endpoint_follows_the_model_and_preserves_custom_endpoints() -> Result<()> {
    let mut config = GeminiLiveConfig::new("offline");
    for model in ["gemini-4-live", "gemini-live-1", "models/gemini-live-1"] {
        model.clone_into(&mut config.model);
        assert!(!config.is_duplex());
        assert_eq!(config.url()?.as_str(), BIDI);
    }
    config.model = "models/gemini-live-duplex-1".into();
    assert!(config.is_duplex());
    assert_eq!(config.url()?.as_str(), INTERACTIONS);
    config.base_url = "ws://127.0.0.1:9000/live".into();
    assert_eq!(config.url()?.as_str(), config.base_url);
    Ok(())
}
