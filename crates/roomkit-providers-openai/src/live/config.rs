use super::{LiveDelegationPolicy, Result, audio::Format, policy::joined};
use roomkit::model::Metadata;
use roomkit_realtime::ConnectOptions;
use serde_json::{Value, json};
use std::{fmt, time::Duration};

pub(super) const URL: &str = "wss://api.openai.com/v1/live/sessions";

/// The Responses model to which the live model delegates reasoning.
#[derive(Clone, Debug)]
pub struct HostedReasoning {
    /// Responses model identifier.
    pub model: String,
    /// Instructions for the reasoning model.
    pub instructions: Option<String>,
    /// Reasoning effort accepted by this model.
    pub reasoning_effort: Option<String>,
    /// Maximum output tokens per response.
    pub max_output_tokens: Option<u64>,
    /// Requested service tier.
    pub service_tier: Option<String>,
    /// Whether calls may run in parallel.
    pub parallel_tool_calls: Option<bool>,
    /// Additional Responses options, applied last. Set `include_input_audio` to
    /// `true` to share up to 15 seconds of caller audio per delegation with an
    /// audio-capable Responses model.
    pub extra: Metadata,
}
impl HostedReasoning {
    /// Delegate to this model using its default options.
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            instructions: None,
            reasoning_effort: None,
            max_output_tokens: None,
            service_tier: None,
            parallel_tool_calls: None,
            extra: Metadata::new(),
        }
    }
    fn wire(&self, tools: &[Value]) -> Value {
        let mut response = Metadata::from_iter([("model".into(), json!(self.model))]);
        if let Some(s) = nonempty(self.instructions.as_deref()) {
            response.insert("instructions".into(), json!(s));
        }
        if let Some(e) = nonempty(self.reasoning_effort.as_deref()) {
            response.insert("reasoning".into(), json!({"effort":e}));
        }
        if let Some(t) = self.max_output_tokens {
            response.insert("max_output_tokens".into(), json!(t));
        }
        if let Some(t) = nonempty(self.service_tier.as_deref()) {
            response.insert("service_tier".into(), json!(t));
        }
        if let Some(t) = self.parallel_tool_calls {
            response.insert("parallel_tool_calls".into(), json!(t));
        }
        if !tools.is_empty() {
            response.insert("tools".into(), json!(format_tools(tools)));
        }
        response.extend(self.extra.clone());
        json!({"type":"responses","responses":response})
    }
}
fn nonempty(value: Option<&str>) -> Option<&str> {
    value.filter(|s| !s.is_empty())
}

/// The application supplies a reasoning backend on the realtime channel.
#[derive(Clone, Copy, Debug, Default)]
pub struct IntegratorReasoning;

/// Where the live model sends reasoning requests.
#[derive(Clone, Debug)]
pub enum LiveReasoning {
    /// OpenAI runs a Responses model and may call the channel's tools.
    Hosted(HostedReasoning),
    /// The application takes each request and returns spoken or silent outputs.
    Integrator(IntegratorReasoning),
}

impl From<HostedReasoning> for LiveReasoning {
    fn from(hosted: HostedReasoning) -> Self {
        Self::Hosted(hosted)
    }
}
impl From<IntegratorReasoning> for LiveReasoning {
    fn from(integrator: IntegratorReasoning) -> Self {
        Self::Integrator(integrator)
    }
}

impl LiveReasoning {
    pub(super) fn hosted(&self) -> Option<&HostedReasoning> {
        match self {
            Self::Hosted(backend) => Some(backend),
            Self::Integrator(_) => None,
        }
    }

    fn wire(&self, tools: &[Value]) -> Value {
        self.hosted()
            .map_or_else(|| json!({"type":"client"}), |hosted| hosted.wire(tools))
    }
}

/// Connection and turn timing for the GPT-Live WebSocket API.
#[derive(Clone)]
pub struct OpenAiLiveConfig<R = HostedReasoning> {
    pub(super) api_key: String,
    /// Complete WebSocket endpoint.
    pub base_url: String,
    /// Speech-to-speech model identifier.
    pub model: String,
    /// Backend handling reasoning and tool calls.
    pub delegation: R,
    /// What the live model is told of that backend, after the system prompt. The live
    /// model sees no tool: without this, the system prompt has to say what the backend can
    /// do and when to delegate.
    pub delegation_policy: Option<LiveDelegationPolicy>,
    /// Silence following an event before the synthesized turn ends.
    pub turn_gap: Duration,
    /// Time to wait for the service to acknowledge a session close.
    pub close_timeout: Duration,
}
impl<R> fmt::Debug for OpenAiLiveConfig<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiLiveConfig")
            .field("model", &self.model)
            .field("turn_gap", &self.turn_gap)
            .field("close_timeout", &self.close_timeout)
            .finish_non_exhaustive()
    }
}
impl OpenAiLiveConfig {
    /// Explicitly choose OpenAI-hosted reasoning.
    pub fn hosted(api_key: impl Into<String>, backend: HostedReasoning) -> Self {
        Self::with_reasoning(api_key, backend)
    }
}
impl OpenAiLiveConfig<IntegratorReasoning> {
    /// Configure GPT-Live to use the channel's application backend.
    pub fn integrator(api_key: impl Into<String>) -> Self {
        Self::with_reasoning(api_key, IntegratorReasoning)
    }
}
impl<R> OpenAiLiveConfig<R> {
    fn with_reasoning(api_key: impl Into<String>, backend: R) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: URL.into(),
            model: "gpt-live-1.1".into(),
            delegation: backend,
            delegation_policy: None,
            turn_gap: Duration::from_millis(800),
            close_timeout: Duration::from_secs(5),
        }
    }
    pub(super) fn into_mode(self) -> OpenAiLiveConfig<LiveReasoning>
    where
        R: Into<LiveReasoning>,
    {
        OpenAiLiveConfig {
            api_key: self.api_key,
            base_url: self.base_url,
            model: self.model,
            delegation: self.delegation.into(),
            delegation_policy: self.delegation_policy,
            turn_gap: self.turn_gap,
            close_timeout: self.close_timeout,
        }
    }
}
/// The server sets reply timing once, at session start.
pub(super) fn speech_eagerness(options: &ConnectOptions) -> Result<Option<&str>> {
    match options
        .provider_config
        .as_ref()
        .and_then(|pc| pc.get("speech_eagerness"))
    {
        None => Ok(None),
        Some(value) => match value.as_str() {
            Some(level @ ("low" | "medium" | "high")) => Ok(Some(level)),
            _ => Err("speech_eagerness must be low, medium or high".into()),
        },
    }
}

impl OpenAiLiveConfig<LiveReasoning> {
    pub(super) fn start(&self, o: &ConnectOptions, format: Format) -> Result<Value> {
        let session = self.session(o, Some(format))?;
        Ok(json!({"type":"session.start","session":session}))
    }
    pub(super) fn session(&self, o: &ConnectOptions, format: Option<Format>) -> Result<Metadata> {
        let tools = o.tools.as_deref().unwrap_or_default();
        self.check_tools(tools)?;
        let mut audio = Metadata::new();
        if let Some(format) = format {
            audio.insert("format".into(), format.wire());
        }
        if let Some(voice) = nonempty(o.voice.as_deref()) {
            audio.insert("output".into(), json!({"voice":voice}));
        }
        let mut session = Metadata::from_iter([("model".into(), json!(self.model))]);
        if !audio.is_empty() {
            session.insert("audio".into(), Value::Object(audio));
        }
        session.insert("delegation".into(), self.delegation.wire(tools));
        if let Some(level) = speech_eagerness(o)? {
            session.insert("speech_eagerness".into(), json!(level));
        }
        if self
            .delegation
            .hosted()
            .and_then(|backend| backend.extra.get("include_input_audio"))
            .is_some_and(|v| !v.is_boolean())
        {
            return Err("include_input_audio must be a boolean".into());
        }
        let instructions = joined(o.system_prompt.as_deref(), self.policy(o));
        if !instructions.is_empty() {
            session.insert("instructions".into(), json!(instructions));
        }
        if let Some(items) = o
            .provider_config
            .as_ref()
            .and_then(|m| m.get("history"))
            .and_then(Value::as_array)
        {
            let mut messages: Vec<_> = items
                .iter()
                .rev()
                .filter_map(history_item)
                .take(128)
                .collect();
            if !messages.is_empty() {
                messages.reverse();
                session.insert("input".into(), json!(messages));
            }
        }
        Ok(session)
    }
    /// The delegation section of a session opened with these options.
    pub(super) fn policy(&self, o: &ConnectOptions) -> Option<String> {
        let tools = o.tools.as_deref().unwrap_or_default();
        Some(self.delegation_policy.as_ref()?.render(tools))
    }
    pub(super) fn check_tools(&self, tools: &[Value]) -> Result<()> {
        if self.delegation.hosted().is_some()
            && roomkit_providers_client::endpoint::is_vendor_endpoint(Some(&self.base_url), &[URL])
        {
            crate::names::OPENAI.check_names(
                tools
                    .iter()
                    .filter(|t| function(t))
                    .map(|t| t["name"].as_str().unwrap_or_default()),
                "OpenAILiveProvider",
            )?;
        }
        Ok(())
    }
}
pub(super) fn history_item(entry: &Value) -> Option<Value> {
    let role = match entry["role"].as_str()? {
        "system" | "developer" => "developer",
        "user" => "user",
        "assistant" => "assistant",
        _ => return None,
    };
    let text = entry["text"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| entry["content"].as_str())?;
    if text.trim().is_empty() {
        return None;
    }
    let kind = if role == "assistant" {
        "output_text"
    } else {
        "input_text"
    };
    Some(json!({"type":"message","role":role,"content":[{"type":kind,"text":text}]}))
}
fn function(tool: &Value) -> bool {
    tool.get("type").is_none_or(|v| v == "function")
}
pub(crate) fn format_tools(tools: &[Value]) -> Vec<Value> {
    tools.iter().map(format_tool).collect()
}
fn format_tool(tool: &Value) -> Value {
    if !function(tool) {
        return tool.clone();
    }
    let mut shaped = Metadata::from_iter([
        ("type".into(), json!("function")),
        (
            "parameters".into(),
            roomkit_ai::declared_parameters(tool.get("parameters")),
        ),
    ]);
    for key in ["name", "description"] {
        if let Some(value) = tool.get(key) {
            shaped.insert(key.into(), value.clone());
        }
    }
    Value::Object(shaped)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_projects_history_audio_and_hosted_tools() {
        let mut backend = HostedReasoning::new("reasoner");
        backend.instructions = Some("rules".into());
        backend.reasoning_effort = Some("low".into());
        backend.parallel_tool_calls = Some(false);
        backend.max_output_tokens = Some(200);
        backend.extra.insert("max_output_tokens".into(), json!(201));
        let conf = OpenAiLiveConfig::hosted("private-key", backend).into_mode();
        assert!(!format!("{conf:?}").contains("private-key"));
        let mut history: Vec<_> = (0..129)
            .map(|i| json!({"role":"user","text":i.to_string()}))
            .collect();
        history.extend([
            json!({"role":"system","content":" system "}),
            json!({"role":"assistant","text":"answer"}),
            json!({"role":"user","text":" "}),
            json!({"role":"tool","text":"omit"}),
        ]);
        let options = ConnectOptions {
            server_vad: false,
            temperature: Some(1.0),
            provider_config: Some(Metadata::from_iter([("history".into(), json!(history))])),
            tools: Some(vec![
                json!({"name":"read","tags":["x"],"strict":true}),
                json!({"type":"web_search"}),
            ]),
            ..Default::default()
        };
        let wire = conf
            .start(&options, Format::new(&options).unwrap())
            .unwrap();
        let session = wire.get("session").unwrap();
        assert_eq!(
            session["audio"],
            json!({"format":{"type":"audio/pcm","rate":24000}})
        );
        assert!(session.get("temperature").is_none() && session.get("server_vad").is_none());
        let r = session.pointer("/delegation/responses").unwrap();
        assert_eq!(
            r["tools"],
            json!([{"type":"function","name":"read","parameters":{"type":"object","properties":{}}},{"type":"web_search"}])
        );
        assert_eq!(r["max_output_tokens"], 201);
        assert_eq!(r["reasoning"], json!({"effort":"low"}));
        assert_eq!(r["parallel_tool_calls"], false);
        let items = session["input"].as_array().unwrap();
        assert_eq!(items.len(), 128);
        assert_eq!(items[0]["content"][0]["text"], "3");
        assert_eq!(
            items[126],
            json!({"type":"message","role":"developer","content":[{"type":"input_text","text":" system "}]})
        );
        assert_eq!(items[127]["content"][0]["type"], "output_text");
    }
    #[test]
    fn validates_live_options_before_connecting() {
        let config = OpenAiLiveConfig::integrator("key").into_mode();
        for bad in [
            Value::Null,
            json!(true),
            json!(1),
            json!("fast"),
            json!(["low"]),
        ] {
            let options = ConnectOptions {
                provider_config: Some(Metadata::from_iter([("speech_eagerness".into(), bad)])),
                ..Default::default()
            };
            assert!(
                config
                    .start(&options, Format::new(&options).unwrap())
                    .is_err()
            );
        }
        let options = ConnectOptions {
            provider_config: Some(Metadata::from_iter([(
                "speech_eagerness".into(),
                json!("medium"),
            )])),
            ..Default::default()
        };
        let session = config
            .start(&options, Format::new(&options).unwrap())
            .unwrap();
        assert_eq!(session["session"]["speech_eagerness"], "medium");
        assert_eq!(session["session"]["delegation"], json!({"type":"client"}));
        let mut backend = HostedReasoning::new("r");
        backend
            .extra
            .insert("include_input_audio".into(), json!("false"));
        let config = OpenAiLiveConfig::hosted("key", backend).into_mode();
        assert!(
            config
                .start(&options, Format::new(&options).unwrap())
                .is_err()
        );
    }

    #[test]
    fn validates_tool_names_on_the_vendor_endpoint_before_connecting() {
        let mut config = OpenAiLiveConfig::hosted("key", HostedReasoning::new("r")).into_mode();
        let invalid = [json!({"name":"space here"})];
        assert!(config.check_tools(&invalid).is_err());
        config.base_url = "ws://localhost/test".into();
        assert!(config.check_tools(&invalid).is_ok());
    }
}
