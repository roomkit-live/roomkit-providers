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
        let mut url = Url::parse(&self.base_url)?;
        if self.model.is_empty() || self.api_key.is_empty() {
            return Err("OpenAI Realtime requires a model and API key".into());
        }
        let loopback = url.host_str().is_some_and(|h| {
            h == "localhost"
                || h.trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        if !(url.scheme() == "wss" || url.scheme() == "ws" && loopback)
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(
                "OpenAI Realtime requires a secure WebSocket or local loopback endpoint".into(),
            );
        }
        url.query_pairs_mut().append_pair("model", &self.model);
        Ok(url)
    }
}

pub(super) struct Settings {
    pub(super) update: Value,
    pub(super) detail: Option<String>,
}
impl Settings {
    #[expect(
        clippy::indexing_slicing,
        reason = "The session and audio.output objects are constructed immediately below."
    )]
    pub(super) fn new(o: &ConnectOptions) -> Result<Self> {
        if o.input_sample_rate != 24_000 || o.output_sample_rate != 24_000 {
            return Err("OpenAI Realtime PCM16 input and output require 24000 Hz".into());
        }
        let pc = o.provider_config.as_ref();
        let detail = match pc.and_then(|c| c.get("image_detail")) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if matches!(s.as_str(), "auto" | "high" | "low") => {
                Some(s.clone())
            }
            _ => return Err("image_detail must be auto, low or high".into()),
        };
        if o.tools.as_ref().is_some_and(|tools| !tools.is_empty()) {
            return Err("tool calls are not supported by this OpenAI Realtime provider".into());
        }
        let pcm = json!({"type":"audio/pcm","rate":24000});
        let mut session = json!({"type":"realtime","output_modalities":["audio"],"audio":{
            "input":{"format":pcm,"turn_detection":o.server_vad.then(||json!({"type":"semantic_vad"})),
                "transcription":{"model":"gpt-4o-transcribe"},"noise_reduction":{"type":"far_field"}},
            "output":{"format":pcm}
        }});
        if let Some(prompt) = &o.system_prompt {
            session["instructions"] = json!(prompt);
        }
        if let Some(voice) = &o.voice {
            session["audio"]["output"]["voice"] = json!(voice);
        }
        Ok(Self {
            detail,
            update: json!({"type":"session.update","session":session}),
        })
    }
}

impl std::fmt::Debug for OpenAiRealtimeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiRealtimeConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}
