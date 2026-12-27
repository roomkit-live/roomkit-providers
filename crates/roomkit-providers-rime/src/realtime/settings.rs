#![expect(
    clippy::indexing_slicing,
    reason = "JSON reads default to null and writes only target objects built here"
)]
use super::Result;
use futures_util::StreamExt;
use roomkit_providers_client::realtime::{Socket, dial, update_session, websocket_url};
use roomkit_realtime::ConnectOptions;
use serde_json::{Value, json};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

pub(super) const VOICES: [&str; 4] = ["astra", "aurora", "brando", "wawona"];

/// Connection settings for Rime Prism. The endpoint and credential are private in logs.
#[derive(Clone, serde::Deserialize)]
pub struct RimeRealtimeConfig {
    /// Bearer token for the Prism endpoint.
    #[serde(skip)]
    pub api_key: String,
    /// Default English voice.
    pub voice_id: String,
    /// Regional service or loopback for development.
    pub websocket_url: String,
    /// Connection and command timeout in seconds.
    pub timeout_s: f64,
    /// Let microphone activity interrupt speech.
    pub interrupt_response: bool,
    /// One of auto, low, medium or high.
    pub eagerness: String,
    /// Turn deadline between 1000 and 10000 ms.
    pub end_of_turn_timeout_ms: u32,
}
impl RimeRealtimeConfig {
    /// Default Prism service with the Astra voice.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            voice_id: "astra".into(),
            websocket_url: "wss://prism.api.rime.ai/v1/realtime".into(),
            timeout_s: 10.0,
            interrupt_response: true,
            eagerness: "auto".into(),
            end_of_turn_timeout_ms: 5000,
        }
    }
    pub(super) fn validate(&self) -> Result<Duration> {
        websocket_url(&self.websocket_url, "Prism")?;
        if self.api_key.is_empty() || !self.api_key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("Prism requires an ASCII token".into());
        }
        let timeout =
            Duration::try_from_secs_f64(self.timeout_s).map_err(|_| "Invalid Prism timeout")?;
        if timeout.is_zero() || tokio::time::Instant::now().checked_add(timeout).is_none() {
            return Err("Invalid Prism timeout".into());
        }
        self.settings(&ConnectOptions::default(), None)?;
        Ok(timeout)
    }
    pub(super) fn settings(&self, o: &ConnectOptions, fixed: Option<&Value>) -> Result<Value> {
        if o.temperature.is_some() {
            return Err("Prism does not support temperature".into());
        }
        let overrides: Overrides = serde_json::from_value(serde_json::to_value(
            o.provider_config.clone().unwrap_or_default(),
        )?)
        .map_err(|_| "Invalid Prism provider_config")?;
        let mut settings = json!({});
        if let Some(voice) = o
            .voice
            .as_ref()
            .or_else(|| fixed.is_none().then_some(&self.voice_id))
        {
            if !VOICES.contains(&voice.as_str()) {
                return Err("Invalid Prism voice".into());
            }
            settings["voice"] = json!(voice);
        }
        let turn = overrides.turn(self, fixed)?;
        if turn != json!({}) {
            settings["turn_detection"] = turn;
        }
        if let Some(prompt) = &o.system_prompt {
            settings["instructions"] = json!(prompt);
        }
        if let Some(tools) = &o.tools {
            settings["tools"] = Value::Array(tools.iter().map(tool).collect::<Result<_>>()?);
        }
        if let Some(truncation) = overrides.truncation {
            settings["truncation"] = truncation;
        }
        if settings.to_string().len() > 1024 * 1024 - 128 {
            return Err("Prism settings exceed 1 MiB".into());
        }
        Ok(settings)
    }
    pub(super) async fn open(&self, settings: Value) -> Result<(Socket, Option<String>)> {
        let mut socket = dial(
            &self.websocket_url,
            "Authorization",
            &format!("Bearer {}", self.api_key),
            "Prism",
        )
        .await?;
        loop {
            match socket.next().await.transpose()? {
                Some(Message::Text(raw))
                    if serde_json::from_str::<Value>(&raw)?["type"] == "session.created" =>
                {
                    break;
                }
                Some(Message::Ping(_) | Message::Pong(_)) => {}
                _ => return Err("Expected Prism session.created".into()),
            }
        }
        update_session(
            socket,
            &json!({"type":"session.update","session":settings}),
            "Prism closed during setup",
            |_| "Prism rejected session settings".into(),
        )
        .await
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Overrides {
    interrupt_response: Option<bool>,
    eagerness: Option<String>,
    end_of_turn_timeout_ms: Option<u32>,
    truncation: Option<Value>,
}
impl Overrides {
    fn turn(&self, c: &RimeRealtimeConfig, fixed: Option<&Value>) -> Result<Value> {
        let mut turn = json!({});
        if let Some(interrupt) = self
            .interrupt_response
            .or_else(|| fixed.is_none().then_some(c.interrupt_response))
        {
            turn["interrupt_response"] = json!(interrupt);
        }
        if let Some(e) = self
            .eagerness
            .as_ref()
            .or_else(|| fixed.is_none().then_some(&c.eagerness))
        {
            if !matches!(e.as_str(), "auto" | "low" | "medium" | "high") {
                return Err("Invalid Prism eagerness".into());
            }
            turn["eagerness"] = json!(e);
        }
        if let Some(t) = self
            .end_of_turn_timeout_ms
            .or_else(|| fixed.is_none().then_some(c.end_of_turn_timeout_ms))
        {
            if !(1000..=10000).contains(&t) {
                return Err("Invalid Prism turn timeout".into());
            }
            turn["prism_end_of_turn_timeout_ms"] = json!(t);
        }
        for key in ["eagerness", "prism_end_of_turn_timeout_ms"] {
            if let Some(old) = fixed
                && turn.get(key).is_some()
                && turn[key] != old[key]
            {
                return Err(format!("Prism {key} is fixed during a call").into());
            }
        }
        Ok(turn)
    }
}
fn tool(raw: &Value) -> Result<Value> {
    if raw.get("type").is_some_and(|t| t != "function") {
        return Err("Prism requires function tools".into());
    }
    let spec = raw.get("function").unwrap_or(raw);
    let name = spec["name"]
        .as_str()
        .filter(|n| !n.is_empty())
        .ok_or("Missing Prism tool name")?;
    let mut value = json!({"type":"function","name":name,"parameters":roomkit_ai::declared_parameters(spec.get("parameters"))});
    for key in ["description", "prism_filler"] {
        if let Some(v) = spec.get(key) {
            value[key] = v.clone();
        }
    }
    Ok(value)
}
