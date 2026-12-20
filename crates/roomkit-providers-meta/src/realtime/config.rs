//! A Muse Voice connection has immutable settings, all sent in the first frame.
use super::Result;
use roomkit_realtime::ConnectOptions;
use serde_json::{Value, json};

pub(super) const MODEL: &str = "muse-realtime-voice-1.0";

/// Who handles work outside the spoken conversation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum MetaDelegation {
    /// No reasoning backend or tool calls.
    #[default]
    Disabled,
    /// Pass the request to the channel's reasoning backend.
    Client,
    /// A hosted Muse model calls application tools through RoomKit.
    Responses,
}

/// Roles accepted in a Muse session's initial history.
#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MetaHistoryRole {
    /// Earlier user message.
    User,
    /// Earlier assistant reply.
    Assistant,
    /// Application instructions.
    Developer,
}

/// One prior text turn. It is context only and cannot trigger a tool.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct MetaHistoryTurn {
    /// Author.
    pub role: MetaHistoryRole,
    /// Message body.
    pub text: String,
}

impl std::fmt::Debug for MetaHistoryTurn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaHistoryTurn")
            .field("role", &self.role)
            .finish_non_exhaustive()
    }
}

/// Connection settings for Muse Realtime Voice. Supply voice and instructions on the channel.
#[derive(Clone, serde::Deserialize)]
pub struct MetaRealtimeConfig {
    /// Raw Meta Model API key. Never include the Bearer prefix.
    #[serde(skip)]
    pub api_key: String,
    /// Speech model id.
    pub model: String,
    /// WebSocket endpoint. Cleartext is accepted for loopback tests only.
    pub base_url: String,
    /// Pause before replying with native VAD, from 200 to 1000 in steps of 200 ms.
    pub endpointing_delay_ms: u32,
    /// Optional per-reply token limit.
    pub max_output_tokens: Option<u32>,
    /// Disabled by default. The mode is fixed for the life of this provider.
    pub delegation: MetaDelegation,
    /// Describe the backend's capabilities, particularly in client mode.
    pub delegation_instructions: Option<String>,
    /// Reasoning model used by the hosted delegation mode.
    pub responses_model: String,
    /// Instructions for the hosted reasoning backend only.
    pub responses_instructions: Option<String>,
    /// Ordered context sent once when the session opens.
    #[serde(default)]
    pub preseeded_history: Vec<MetaHistoryTurn>,
    /// Allow Meta's separately billed web search in hosted mode.
    pub web_search: bool,
}

impl std::fmt::Debug for MetaRealtimeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaRealtimeConfig")
            .field("model", &self.model)
            .field("delegation", &self.delegation)
            .finish_non_exhaustive()
    }
}

impl MetaRealtimeConfig {
    /// Use native turn detection on the hosted service, without delegation.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: MODEL.into(),
            base_url: "wss://api.meta.ai/v1/voice/realtime".into(),
            endpointing_delay_ms: 600,
            max_output_tokens: None,
            delegation: MetaDelegation::Disabled,
            delegation_instructions: None,
            responses_model: "muse-ember-1.1".into(),
            web_search: false,
            responses_instructions: None,
            preseeded_history: Vec::new(),
        }
    }

    pub(super) fn validate(&self) -> Result<()> {
        if self.api_key.is_empty() || !self.api_key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("invalid Meta API key".into());
        }
        roomkit_providers_client::realtime::websocket_url(&self.base_url, "Meta Realtime")?;
        if self.model.trim().is_empty() || self.max_output_tokens == Some(0) {
            return Err("Muse requires a model and a positive token limit".into());
        }
        if !matches!(self.endpointing_delay_ms, 200 | 400 | 600 | 800 | 1000) {
            return Err("endpointing_delay_ms must be 200, 400, 600, 800 or 1000".into());
        }
        if self.responses_instructions.is_some() && self.delegation != MetaDelegation::Responses {
            return Err("responses_instructions requires RESPONSES delegation".into());
        }
        if self
            .preseeded_history
            .iter()
            .any(|turn| turn.text.trim().is_empty())
        {
            return Err("preseeded_history requires nonempty text".into());
        }
        if self.web_search && self.delegation != MetaDelegation::Responses {
            return Err("web_search requires RESPONSES delegation".into());
        }
        if self.delegation == MetaDelegation::Responses && self.responses_model.trim().is_empty() {
            return Err("RESPONSES delegation requires a reasoning model".into());
        }
        if self.delegation == MetaDelegation::Disabled && self.delegation_instructions.is_some() {
            return Err("delegation_instructions requires delegation".into());
        }
        Ok(())
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "Only the output and session objects constructed here are mutated."
    )]
    pub(super) fn handshake(&self, o: &ConnectOptions) -> Result<Value> {
        if o.input_sample_rate != 24000 || o.output_sample_rate != 24000 {
            return Err(
                "Muse Realtime Voice requires PCM16 at 24000 Hz for both input and output".into(),
            );
        }
        if o.temperature.is_some() {
            return Err("Muse Realtime Voice does not support temperature".into());
        }
        let format = json!({"type": "audio/pcm", "rate": 24_000});
        let vad = if o.server_vad {
            json!({"type": "native_vad", "endpointing_delay_ms": self.endpointing_delay_ms})
        } else {
            json!({"type": "manual_endpointing"})
        };
        let mut output = json!({"format": format});
        if let Some(voice) = &o.voice {
            output["voice"] = json!(voice);
        }
        let mut session = json!({
            "audio": {
                "input": {
                    "format": format,
                    "turn_detection": {"create_response": true, "vad_settings": vad}
                },
                "output": output
            }
        });
        if let Some(prompt) = &o.system_prompt {
            session["instructions"] = json!(prompt);
        }
        if let Some(limit) = self.max_output_tokens {
            session["max_output_tokens"] = json!(limit);
        }
        if !self.preseeded_history.is_empty() {
            session["preseeded_history"] = json!(self.preseeded_history);
        }
        if let Some(instructions) = &self.delegation_instructions {
            session["delegation_instructions"] = json!(instructions);
        }
        let tools = o.tools.as_deref().unwrap_or_default();
        if !tools.is_empty() && self.delegation != MetaDelegation::Responses {
            return Err("only RESPONSES delegation accepts tools on the Muse connection".into());
        }
        match self.delegation {
            MetaDelegation::Disabled => {}
            MetaDelegation::Client => session["delegation"] = json!({"type":"CLIENT"}),
            MetaDelegation::Responses => {
                let mut functions = tools.iter().map(function).collect::<Result<Vec<_>>>()?;
                if self.web_search {
                    functions.push(json!({"type":"web_search"}));
                }
                session["delegation"] = json!({
                    "type": "RESPONSES",
                    "responses": {"model": self.responses_model, "tools": functions}
                });
                if let Some(instructions) = &self.responses_instructions {
                    session["delegation"]["responses"]["instructions"] = json!(instructions);
                }
            }
        }
        Ok(json!({
            "model": self.model,
            "authorization": {"access_token": self.api_key},
            "session": session
        }))
    }
}

fn function(tool: &Value) -> Result<Value> {
    if tool.get("type").is_some_and(|t| t != "function") {
        return Err("Muse accepts only function declarations from RoomKit".into());
    }
    let name = tool
        .get("name")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
        .ok_or("missing Muse function name")?;
    let parameters = tool
        .get("parameters")
        .cloned()
        .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
    Ok(json!({
        "type": "function",
        "name": name,
        "description": tool.get("description").and_then(Value::as_str).unwrap_or_default(),
        "parameters": parameters
    }))
}
