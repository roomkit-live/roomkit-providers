//! Endpoint, delegation and first `session.update` of a Qwen Audio Live session.
use super::Result;
use crate::live::config::history_item;
use roomkit::model::Metadata;
use roomkit_providers_client::realtime::websocket_url;
use roomkit_realtime::ConnectOptions;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) const LIVE_4: &str = "qwen-audio-4-live";
pub(super) const LIVE_3_1: &str = "qwen-audio-3.1-live";
// The 3.1 service names its frontend apart from the model of the endpoint.
const FRONTEND_3_1: &str = "qwen-audio-4.0-realtime-preview";
// What the service keeps of a conversation given at the start.
const HISTORY_MESSAGES: usize = 128;
const HISTORY_BYTES: usize = 1024 * 1024;

/// The delegation section of the service's own prompt. A session's
/// instructions replace that prompt whole, and a voice model told nothing of
/// its backend never hands it work.
const DELEGATION_POLICY: &str = "\
## Delegation Policy

Delegate to the backend when:
- The request requires careful reasoning, time to think, or up-to-date or real-time information.
- A correction from the user changes the work requested earlier.
- You are unsure whether you can handle a task. Check with the backend before telling the user that you cannot do it.

Do not delegate to the backend when:
- You can answer from the conversation context, results that are still valid, or common knowledge.
- You need a brief clarification before you can understand the request.
- You can handle the request without complex reasoning or external information. Examples include chatting, telling stories, reciting poetry, speaking a dialect, providing emotional support, role-playing, repeating speech, interpreting simultaneously, and singing.
- You can complete the request using the available frontend tools and their results. Use those tools directly.";

/// Regional `QwenCloud` duplex session and its hosted reasoning model.
#[derive(Clone)]
pub struct QwenLiveConfig {
    pub(super) api_key: String,
    /// One of ap-southeast-1 or cn-beijing.
    pub region: String,
    /// Optional complete WebSocket address, for a gateway or test peer.
    pub base_url: Option<String>,
    /// `qwen-audio-4-live` or `qwen-audio-3.1-live`.
    pub model: String,
    /// Hosted model which performs reasoning. `None` leaves every answer to
    /// the voice model, which `qwen-audio-3.1-live` cannot do.
    pub backend_model: Option<String>,
    /// Instructions for the hosted model. By default `qwen-audio-4-live` uses
    /// the service's own.
    pub backend_instructions: Option<String>,
    /// When `qwen-audio-4-live` hands work to the hosted model, added after a
    /// session's system prompt. `None` adds the service's own policy, which a
    /// system prompt replaces otherwise. An empty text adds nothing.
    pub delegation_policy: Option<String>,
    /// Allow the voice model to call application tools.
    pub frontend_tools: bool,
    /// Seconds without conversation, from 5 to 60, after which
    /// `qwen-audio-4-live` goes on standby, billed at a lower rate. The caller's
    /// voice wakes it. `None` keeps the session active.
    pub idle_timeout_s: Option<u32>,
    /// How sure of hearing speech the service must be to wake from standby,
    /// from 0 (sensitive) to 1.
    pub wake_threshold: f64,
    /// Quiet period that completes each speaker's transcript.
    pub turn_gap: Duration,
}

impl QwenLiveConfig {
    /// Use the Singapore endpoint, Qwen Audio 4 Live, Qwen4 Max and no
    /// application tools.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            region: "ap-southeast-1".into(),
            base_url: None,
            model: LIVE_4.into(),
            backend_model: Some("qwen4-max".into()),
            backend_instructions: None,
            delegation_policy: None,
            frontend_tools: false,
            idle_timeout_s: None,
            wake_threshold: 0.5,
            turn_gap: Duration::from_millis(800),
        }
    }

    /// Whether the session speaks the protocol of `qwen-audio-3.1-live`.
    pub(super) fn legacy(&self) -> bool {
        self.model == LIVE_3_1
    }

    pub(super) fn check(&self) -> Result<()> {
        if !matches!(self.region.as_str(), "ap-southeast-1" | "cn-beijing") {
            return Err("Unsupported Qwen Audio Live region".into());
        }
        if !matches!(self.model.as_str(), LIVE_4 | LIVE_3_1) {
            return Err("Unsupported Qwen Audio Live model".into());
        }
        if self.api_key.trim().is_empty()
            || self
                .backend_model
                .as_ref()
                .is_some_and(|model| model.trim().is_empty())
            || self.turn_gap.is_zero()
            || tokio::time::Instant::now()
                .checked_add(self.turn_gap)
                .is_none()
        {
            return Err(
                "Qwen Live requires credentials, a hosted model and a positive turn gap".into(),
            );
        }
        if self.idle_timeout_s.is_some_and(|s| !(5..=60).contains(&s)) {
            return Err("Qwen Live goes on standby after 5 to 60 seconds".into());
        }
        if !(0.0..=1.0).contains(&self.wake_threshold) {
            return Err("Qwen Live requires a wake threshold from 0 to 1".into());
        }
        if self.legacy() && (self.backend_model.is_none() || self.idle_timeout_s.is_some()) {
            return Err(format!(
                "{LIVE_3_1} requires a hosted model and has no standby. Use {LIVE_4}."
            )
            .into());
        }
        self.url().map(drop)
    }

    pub(super) fn url(&self) -> Result<reqwest::Url> {
        let endpoint = format!(
            "wss://{}.maas.qwencloudapi.com/api-ws/v1/live?model={}",
            self.region, self.model
        );
        websocket_url(self.base_url.as_deref().unwrap_or(&endpoint), "Qwen Live")
    }

    fn delegation(&self) -> Value {
        let Some(model) = &self.backend_model else {
            return json!({"type":"none"});
        };
        let mut backend = Metadata::new();
        backend.insert("model".into(), json!(model));
        if let Some(prompt) = &self.backend_instructions {
            backend.insert("instructions".into(), json!(prompt));
        }
        json!({"type":"responses","responses":backend})
    }

    /// The caller's prompt, with what the voice model must know of its backend.
    fn instructions(&self, prompt: &str) -> String {
        let policy = self.delegation_policy.as_deref();
        let policy = policy.unwrap_or(DELEGATION_POLICY);
        // An explicit empty prompt clears the service's, policy included.
        if self.legacy() || self.backend_model.is_none() || prompt.is_empty() || policy.is_empty() {
            return prompt.into();
        }
        format!("{prompt}\n\n{policy}")
    }

    pub(super) fn setup(&self, options: &ConnectOptions) -> Result<Value> {
        if options.input_sample_rate != 16000
            || options.output_sample_rate != 24000
            || !options.server_vad
        {
            return Err("Qwen Live requires 16 kHz input, 24 kHz output and server VAD".into());
        }
        let extra = options.provider_config.as_ref();
        if options.temperature.is_some()
            || extra.is_some_and(|c| c.keys().any(|key| key != "history"))
        {
            return Err("Unsupported Qwen Live session settings".into());
        }
        let mut session = Metadata::new();
        if self.legacy() {
            session.insert("model".into(), json!(FRONTEND_3_1));
            session.insert("turn_detection".into(), json!({"type":"duplex"}));
        }
        session.insert("modalities".into(), json!(["text", "audio"]));
        session.insert("delegation".into(), self.delegation());
        if let Some(seconds) = self.idle_timeout_s {
            session.insert("idle_timeout_s".into(), json!(seconds));
            session.insert(
                "wake_policy".into(),
                json!({"type":"speech","vad_threshold":self.wake_threshold}),
            );
        }
        if let Some(tools) = options.tools.as_deref().filter(|t| !t.is_empty()) {
            if !self.frontend_tools {
                return Err("Qwen Live requires frontend_tools for application tools".into());
            }
            session.insert("tools".into(), json!(crate::live::format_tools(tools)));
        }
        if let Some(prompt) = &options.system_prompt {
            session.insert("instructions".into(), json!(self.instructions(prompt)));
        }
        if let Some(voice) = &options.voice {
            session.insert("voice".into(), json!(voice));
        }
        if let Some(history) = extra.and_then(|c| c.get("history")) {
            let messages = history_messages(history)?;
            if !messages.is_empty() {
                if self.legacy() {
                    return Err(format!("{LIVE_3_1} takes no history. Use {LIVE_4}.").into());
                }
                session.insert("input".into(), json!(messages));
            }
        }
        Ok(json!({"type":"session.update","session":session,"event_id":"0"}))
    }
}

/// The latest messages the service accepts, oldest first. It takes what the
/// caller and the assistant said, and refuses the whole session above its
/// limits.
fn history_messages(history: &Value) -> Result<Vec<Value>> {
    let entries = history
        .as_array()
        .ok_or("Qwen Live requires a list of history messages")?;
    let mut size = 0;
    let mut messages: Vec<_> = entries
        .iter()
        .rev()
        .filter(|entry| matches!(entry["role"].as_str(), Some("user" | "assistant")))
        .filter_map(history_item)
        .take(HISTORY_MESSAGES)
        .take_while(|message| {
            size += message.to_string().len() + 1;
            size < HISTORY_BYTES
        })
        .collect();
    messages.reverse();
    Ok(messages)
}

impl std::fmt::Debug for QwenLiveConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenLiveConfig")
            .field("model", &self.model)
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_prompt_is_followed_by_the_service_policy() {
        let options = ConnectOptions {
            system_prompt: Some("Be brief.".into()),
            ..Default::default()
        };
        let update = QwenLiveConfig::new("key").setup(&options).unwrap();
        let instructions = update.pointer("/session/instructions").unwrap();
        assert_eq!(*instructions, format!("Be brief.\n\n{DELEGATION_POLICY}"));
        // Without a prompt the service keeps its persona and its policy.
        let update = QwenLiveConfig::new("key")
            .setup(&ConnectOptions::default())
            .unwrap();
        assert!(update.pointer("/session/instructions").is_none());
    }
}
