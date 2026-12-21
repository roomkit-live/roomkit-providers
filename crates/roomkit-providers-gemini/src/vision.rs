//! One image and a prompt per vision query.

use crate::config::seconds;
use crate::{Gemini, GeminiConfig};
use roomkit::{
    model::Metadata,
    video::{VideoFrame, VideoFuture, VisionProvider, VisionResult},
};
use roomkit_ai::{AiContext, ProviderError, schema_for_generate};
use roomkit_providers_client::{Exit, HttpTransport};
use roomkit_providers_client::{
    Failure,
    vision::{self, Analysis, JpegVision},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

const LABEL: &str = "gemini-vision";

/// Settings for one vision session. The key is omitted from debug output.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeminiVisionConfig {
    /// API credential.
    pub api_key: String,
    /// Model identifier.
    pub model: String,
    /// Description request used without a prompt override.
    pub prompt: String,
    /// Output token limit.
    pub max_tokens: u32,
    /// Sampling temperature.
    pub temperature: f64,
    /// Request timeout.
    #[serde(deserialize_with = "seconds")]
    pub timeout: Duration,
    /// Connection timeout.
    #[serde(deserialize_with = "seconds")]
    pub connect_timeout: Duration,
    /// Additional generation settings in JSON form.
    pub extra_config: Metadata,
}

impl Default for GeminiVisionConfig {
    fn default() -> Self {
        Self {
            prompt: vision::PROMPT.into(),
            temperature: 0.3,
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(5),
            api_key: String::new(),
            model: crate::config::MODEL.into(),
            max_tokens: 1024,
            extra_config: Metadata::new(),
        }
    }
}

impl std::fmt::Debug for GeminiVisionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeminiVisionConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

/// A remote, single-frame vision provider.
#[derive(Debug)]
pub struct GeminiVision {
    client: Gemini,
    config: GeminiVisionConfig,
    name: String,
    endpoint: reqwest::Url,
    refused_budget: AtomicBool,
}

impl VisionProvider for GeminiVision {
    fn name(&self) -> &str {
        &self.name
    }
    fn supports_response_schema(&self) -> bool {
        true
    }
    fn analyze_frame<'a>(
        &'a self,
        frame: &'a VideoFrame,
        prompt: Option<&'a str>,
        schema: Option<&'a Metadata>,
    ) -> VideoFuture<'a, VisionResult> {
        vision::analyze(self, frame, prompt, schema)
    }
}

impl JpegVision for GeminiVision {
    fn analyze_jpeg<'a>(
        &'a self,
        jpeg: &'a [u8],
        prompt: Option<&'a str>,
        schema: Option<&'a Metadata>,
    ) -> Analysis<'a> {
        Box::pin(async move {
            let context = AiContext {
                response_schema: schema.cloned(),
                ..AiContext::default()
            };
            schema_for_generate(&context, self.supports_response_schema(), false, LABEL)?;
            let query = prompt
                .filter(|p| !p.is_empty())
                .unwrap_or(&self.config.prompt);
            self.describe(jpeg, query, &context).await.map_err(|mut e| {
                LABEL.clone_into(&mut e.provider);
                e
            })
        })
    }
}

use crate::folding::{REFUSALS, finish_reason_of};
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit_ai::check_schema_answer;
use roomkit_providers_client::{Call, endpoint::joined};
use std::sync::atomic::{AtomicBool, Ordering};

impl GeminiVision {
    /// Build a non-streaming Developer API client for selected frames.
    ///
    /// # Errors
    /// Invalid endpoint, credentials or timeout.
    pub fn new(config: GeminiVisionConfig) -> Result<Self, ProviderError> {
        Self::build(config, None)
    }

    /// Use a trusted transport for every frame, including the budget retry.
    ///
    /// # Errors
    /// The same configuration errors as [`Self::new`].
    pub fn with_transport(
        config: GeminiVisionConfig,
        host: Arc<dyn HttpTransport>,
    ) -> Result<Self, ProviderError> {
        Self::build(config, Some(host))
    }

    fn build(
        mut config: GeminiVisionConfig,
        transport: Option<Arc<dyn HttpTransport>>,
    ) -> Result<Self, ProviderError> {
        let mut chat = GeminiConfig::new(std::mem::take(&mut config.api_key));
        chat.model.clone_from(&config.model);
        chat.timeout = config.timeout;
        chat.connect_timeout = config.connect_timeout;
        let client = Gemini::built(chat, transport).map_err(|f| Exit::unbuilt(LABEL, &f))?;
        let path = format!("/models/{}:generateContent", config.model);
        let endpoint =
            joined(crate::endpoint::DEVELOPER_API, &path).map_err(|f| client.exit.leave(&f))?;
        Ok(Self {
            name: format!("{LABEL}:{}", config.model),
            config,
            client,
            endpoint,
            refused_budget: AtomicBool::new(false),
        })
    }

    fn request(&self, jpeg: &[u8], query: &str, context: &AiContext) -> (Value, bool) {
        let mut body = Metadata::new();
        body.insert("contents".into(),json!([{"role":"user","parts":[{"text":query},{"inlineData":{"mimeType":"image/jpeg","data":STANDARD.encode(jpeg)}}]}]));
        let mut settings = Metadata::new();
        settings.insert("maxOutputTokens".into(), self.config.max_tokens.into());
        settings.insert("temperature".into(), self.config.temperature.into());
        for (name, value) in &self.config.extra_config {
            let key = camel(name);
            match key.as_str() {
                "automaticFunctionCalling" => {}
                "systemInstruction" if value.is_string() => {
                    body.insert(key, json!({"parts":[{"text":value}]}));
                }
                "systemInstruction" | "safetySettings" | "tools" | "toolConfig"
                | "cachedContent" => {
                    body.insert(key, setting(value));
                }
                _ => {
                    settings.insert(key, setting(value));
                }
            }
        }

        if let Some(schema) = &context.response_schema {
            settings.insert("responseMimeType".into(), "application/json".into());
            settings.insert("responseJsonSchema".into(), Value::Object(schema.clone()));
        }
        let automatic = ["gemini-2.5", "gemini-3"]
            .iter()
            .any(|p| self.config.model.starts_with(p))
            && settings.get("thinkingConfig").is_none()
            && !self.refused_budget.load(Ordering::Relaxed);
        if automatic {
            settings.insert("thinkingConfig".into(), json!({"thinkingBudget":0}));
        }
        body.insert("generationConfig".into(), Value::Object(settings));
        (Value::Object(body), automatic)
    }

    async fn ask(&self, body: &Value) -> Result<Value, ProviderError> {
        let leave = |f| self.client.exit.leave(&f);
        let bytes = serde_json::to_vec(body).map_err(|_| leave(Failure::unwritten()))?;
        let call = Call {
            url: &self.endpoint,
            headers: &self.client.headers,
            body: Some(&bytes),
            token: None,
        };
        let (raw, _) = self.client.client.send(call).await.map_err(leave)?;
        let answer: Value =
            serde_json::from_slice(&raw).map_err(|e| leave(Failure::malformed(&e)))?;
        if let Some(error) = answer.get("error") {
            return Err(leave(Failure::error_object(error)));
        }
        Ok(answer)
    }

    async fn describe(
        &self,
        jpeg: &[u8],
        query: &str,
        context: &AiContext,
    ) -> Result<VisionResult, ProviderError> {
        let (mut body, automatic) = self.request(jpeg, query, context);
        let answer = match self.ask(&body).await {
            Err(e) if automatic && e.status_code == Some(400) => {
                // Only remove a setting we supplied. Remember a successful retry.
                if let Some(settings) = body
                    .get_mut("generationConfig")
                    .and_then(Value::as_object_mut)
                {
                    settings.remove("thinkingConfig");
                }
                let answer = self.ask(&body).await?;
                self.refused_budget.store(true, Ordering::Relaxed);
                answer
            }
            other => other?,
        };
        self.result(&answer, context)
    }

    fn result(&self, answer: &Value, context: &AiContext) -> Result<VisionResult, ProviderError> {
        let first = answer.pointer("/candidates/0").unwrap_or(&Value::Null);
        let text: String = first
            .pointer("/content/parts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|part| part.get("thought").and_then(Value::as_bool) != Some(true))
            .filter_map(|part| part.get("text")?.as_str())
            .collect();
        let mut result = VisionResult::new(text.trim().to_owned());
        if let Some(schema) = &context.response_schema {
            let finish = first.get("finishReason").and_then(Value::as_str);
            let refusal = finish.filter(|f| REFUSALS.contains(f)).or_else(|| {
                answer
                    .pointer("/promptFeedback/blockReason")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && *s != "BLOCK_REASON_UNSPECIFIED")
            });
            check_schema_answer(
                &result.description,
                schema,
                LABEL,
                refusal,
                finish_reason_of(finish),
            )?;
        }
        result
            .metadata
            .insert("model".into(), json!(self.config.model));
        if let Some(usage) = answer.get("usageMetadata").filter(|u| u.is_object()) {
            result.metadata.insert("usage".into(),json!({
                "prompt_tokens":usage["promptTokenCount"],"completion_tokens":usage["candidatesTokenCount"],
                "thinking_tokens":usage["thoughtsTokenCount"],
            }));
        }
        Ok(result)
    }
}

// Accept SDK snake_case and native wire keys. Schema property names are user data.
fn camel(key: &str) -> String {
    let mut pieces = key.split('_');
    let mut result = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        let mut chars = piece.chars();
        if let Some(c) = chars.next() {
            result.push(c.to_ascii_uppercase());
            result.push_str(chars.as_str());
        }
    }
    result
}

fn setting(value: &Value) -> Value {
    match value {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| {
                    let key = camel(k);
                    let inner = if matches!(
                        key.as_str(),
                        "properties" | "parameters" | "responseJsonSchema"
                    ) {
                        v.clone()
                    } else {
                        setting(v)
                    };
                    (key, inner)
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(setting).collect()),
        Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Null => value.clone(),
    }
}
