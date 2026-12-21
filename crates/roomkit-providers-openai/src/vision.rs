//! One image and a prompt per vision query.

use crate::config::form::seconds;
use crate::{OpenAi, OpenAiConfig};
use roomkit::{
    model::Metadata,
    video::{VideoFrame, VideoFuture, VisionProvider, VisionResult},
};
use roomkit_ai::{AiContext, ProviderError, schema_for_generate};
use roomkit_providers_client::{
    Failure,
    vision::{self, Analysis, JpegVision},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

const LABEL: &str = "openai-vision";

/// Settings for one vision session. The key is omitted from debug output.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OpenAiVisionConfig {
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
    /// Chat Completions API root.
    pub base_url: String,
    /// Image detail, one of low, high or auto.
    pub detail: String,
    /// Set to false for servers that do not enforce response schemas.
    pub supports_response_schema: bool,
}

impl Default for OpenAiVisionConfig {
    fn default() -> Self {
        Self {
            prompt: vision::PROMPT.into(),
            temperature: 0.3,
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(5),
            api_key: "ollama".into(),
            base_url: "http://localhost:11434/v1".into(),
            model: "qwen3.5".into(),
            detail: "low".into(),
            max_tokens: 100,
            supports_response_schema: true,
        }
    }
}

impl std::fmt::Debug for OpenAiVisionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiVisionConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

/// A remote, single-frame vision provider.
#[derive(Debug)]
pub struct OpenAiVision {
    client: OpenAi,
    config: OpenAiVisionConfig,
    name: String,
}

impl VisionProvider for OpenAiVision {
    fn name(&self) -> &str {
        &self.name
    }
    fn supports_response_schema(&self) -> bool {
        self.config.supports_response_schema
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

impl JpegVision for OpenAiVision {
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

use roomkit_ai::image::to_data_uri;
use roomkit_providers_client::{Exit, HttpTransport};
use std::sync::Arc;

impl OpenAiVision {
    /// Open a Chat Completions vision session.
    ///
    /// # Errors
    /// Invalid endpoint, credentials, timeouts or detail level.
    pub fn new(config: OpenAiVisionConfig) -> Result<Self, ProviderError> {
        Self::build(config, None)
    }

    /// Send all requests through a trusted application transport.
    ///
    /// # Errors
    /// The same configuration errors as [`Self::new`].
    pub fn with_transport(
        config: OpenAiVisionConfig,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, ProviderError> {
        Self::build(config, Some(transport))
    }

    fn build(
        mut config: OpenAiVisionConfig,
        transport: Option<Arc<dyn HttpTransport>>,
    ) -> Result<Self, ProviderError> {
        if !matches!(config.detail.as_str(), "low" | "high" | "auto") {
            return Err(Exit::unbuilt(
                LABEL,
                &Failure::unbuilt("invalid image detail"),
            ));
        }
        let mut chat = OpenAiConfig::new(std::mem::take(&mut config.api_key), &config.model);
        chat.base_url = Some(config.base_url.clone());
        chat.timeout = config.timeout;
        chat.connect_timeout = config.connect_timeout;
        let client = match transport {
            Some(host) => OpenAi::with_transport(chat, host)?,
            None => OpenAi::new(chat)?,
        };
        Ok(Self {
            name: format!("{LABEL}:{}", config.model),
            config,
            client,
        })
    }

    fn body(&self, jpeg: &[u8], query: &str, context: &AiContext) -> Value {
        let mut body = Metadata::new();
        body.insert("model".into(), json!(self.config.model));
        body.insert("messages".into(),json!([{"role":"user","content":[
            {"type":"text","text":query},
            {"type":"image_url","image_url":{"url":to_data_uri(jpeg,"image/jpeg"),"detail":self.config.detail}}
        ]} ]));
        let profile = &self.client.config;
        let cap = if profile.takes_max_completion_tokens() {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        body.insert(cap.into(), self.config.max_tokens.into());
        if profile.takes_temperature() {
            body.insert("temperature".into(), self.config.temperature.into());
        }
        if let Some(schema) = &context.response_schema {
            body.insert(
                "response_format".into(),
                crate::request::json_schema_format(schema),
            );
        }
        Value::Object(body)
    }

    async fn describe(
        &self,
        jpeg: &[u8],
        query: &str,
        context: &AiContext,
    ) -> Result<VisionResult, ProviderError> {
        let leave = |failure| self.client.exit.leave_for(context, &failure);
        let bytes = serde_json::to_vec(&self.body(jpeg, query, context))
            .map_err(|_| leave(Failure::unwritten()))?;
        let (raw, is_json) = self
            .client
            .client
            .send(self.client.asking(&bytes))
            .await
            .map_err(leave)?;
        let answer = crate::answer::read(
            &raw,
            is_json,
            context,
            &self.config.model,
            self.client.vendor(),
        )
        .map_err(leave)?;
        if !answer.tool_calls.is_empty() {
            return Err(leave(Failure::unbuilt("unexpected vision tool call")));
        }
        let mut result = VisionResult::new(answer.content.trim().to_owned());
        result
            .metadata
            .insert("model".into(), json!(self.config.model));
        let count = |k: &str| answer.usage.get(k).and_then(Value::as_u64);
        let prompt = count("input_tokens")
            .and_then(|n| n.checked_add(count("cache_read_input_tokens").unwrap_or_default()));
        result.metadata.insert(
            "usage".into(),
            json!({"prompt_tokens":prompt,"completion_tokens":count("output_tokens")}),
        );
        Ok(result)
    }
}
