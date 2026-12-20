//! Muse Glimmer 1.5 on a user-managed Muse Inference server.
use crate::{
    OpenAi, OpenAiConfig,
    vendor::{Vendor, vendor_provider},
};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

/// A Glimmer 1.5 deployment. The installed checkpoint determines image support.
#[derive(Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct MuseInferenceConfig {
    /// The alias returned by GET /v1/models.
    pub model: String,
    /// Server API base including /v1. The local server needs no key.
    pub base_url: String,
    /// Enable only for a vision export.
    pub vision: bool,
    /// One of low, medium, high and xhigh. Low suits interactive turns.
    pub reasoning_effort: String,
    /// Output budget including reasoning.
    pub max_tokens: u32,
    /// Timeout between reads, in seconds.
    pub timeout_s: u32,
}

impl std::fmt::Debug for MuseInferenceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MuseInferenceConfig")
            .field("model", &self.model)
            .field("vision", &self.vision)
            .field("reasoning_effort", &self.reasoning_effort)
            .finish_non_exhaustive()
    }
}

/// Identify the official GGUF repository, checkpoint files and server alias.
#[doc(hidden)]
pub fn is_glimmer_15(model: &str) -> bool {
    let name = model.to_ascii_lowercase().replace('_', "-");
    name.contains("glimmer-1.5") || name == "glimmer-1-5"
}

impl Default for MuseInferenceConfig {
    fn default() -> Self {
        Self {
            model: "glimmer_1_5".into(),
            base_url: "http://127.0.0.1:8000/v1".into(),
            vision: false,
            reasoning_effort: "low".into(),
            max_tokens: 4096,
            timeout_s: 120,
        }
    }
}

fn refused(message: &str) -> ProviderError {
    ProviderError::new(
        message,
        ProviderErrorOptions {
            provider: "muse_inference".into(),
            before_request: true,
            ..Default::default()
        },
    )
}

pub(crate) fn validate(
    effort: Option<&str>,
    messages: &[Value],
    vision: bool,
) -> Result<(), ProviderError> {
    if !matches!(effort, Some("low" | "medium" | "high" | "xhigh")) {
        return Err(refused(
            "Glimmer 1.5 requires low, medium, high or xhigh reasoning effort",
        ));
    }
    for part in messages
        .iter()
        .filter_map(|m| m.get("content")?.as_array())
        .flatten()
    {
        if let Some(image) = part.get("image_url") {
            if !vision {
                return Err(refused(
                    "Glimmer image input requires a vision checkpoint and vision=true",
                ));
            }
            if !image
                .get("url")
                .and_then(Value::as_str)
                .is_some_and(|url| url.starts_with("data:image/"))
            {
                return Err(refused("Muse Inference requires an inline image"));
            }
        }
    }
    Ok(())
}

impl MuseInferenceConfig {
    const VENDOR: Vendor = Vendor::MuseInference;
    fn provider(self) -> Result<OpenAi, ProviderError> {
        validate(Some(&self.reasoning_effort), &[], self.vision)?;
        if self.model.trim().is_empty() || self.max_tokens == 0 || self.timeout_s == 0 {
            return Err(refused(
                "a served model and positive token and timeout limits are required",
            ));
        }
        let url = roomkit_providers_client::endpoint::joined(&self.base_url, "")
            .map_err(|_| refused("invalid Muse Inference URL"))?;
        if roomkit_providers_client::endpoint::has_user_information(&url)
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(refused(
                "Muse Inference URLs cannot contain credentials, a query or a fragment",
            ));
        }
        let config = OpenAiConfig {
            base_url: Some(self.base_url),
            max_tokens: Some(self.max_tokens),
            timeout: Duration::from_secs(self.timeout_s.into()),
            vision: self.vision,
            reasoning_effort: Some(self.reasoning_effort),
            supports_response_schema: Some(false),
            supports_response_schema_with_tools: Some(false),
            extra_body: Some(
                [
                    ("top_p".to_owned(), json!(0.95)),
                    ("top_k".to_owned(), json!(64)),
                ]
                .into_iter()
                .collect(),
            ),
            ..OpenAiConfig::new("", self.model)
        };
        OpenAi::for_vendor(config, Self::VENDOR)
    }
}

vendor_provider!(
    /// Glimmer 1.5 served by Muse Inference. Uses the deployment's live model list.
    MuseInference, MuseInferenceConfig, built by its configuration
);

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit_ai::{AiContext, AiProvider, AiTool};
    #[test]
    fn glimmer_gguf_uses_its_template_even_when_thinking_is_off() {
        let config = OpenAiConfig::new("none", "meta-models/Muse-Glimmer-1.5-30B-GGUF:Q4_K");
        let provider = OpenAi::for_llamacpp(config, 1234, None).unwrap();
        let request = AiContext {
            thinking_budget: Some(0),
            ..Default::default()
        };
        let body = provider.asked().body(&request, false).unwrap();
        assert_eq!(
            body["chat_template_kwargs"],
            json!({"reasoning_effort":"low"})
        );
        assert!(!body.contains_key("reasoning_budget_tokens"));
    }

    #[test]
    fn glimmer_uses_graded_effort_even_with_tools() {
        let mut provider = MuseInference::new(MuseInferenceConfig::default()).unwrap();
        assert!(!provider.supports_vision());
        assert!(!provider.supports_response_schema());
        let inner = provider.openai_mut();
        let mut request = AiContext {
            tools: vec![AiTool::new("lookup", "Find a city").unwrap()],
            ..Default::default()
        };
        for effort in ["low", "medium", "high", "xhigh", "none"] {
            request.reasoning_effort = Some(effort.into());
            let body = inner.asked().body(&request, true).unwrap();
            assert_eq!(
                body["reasoning_effort"],
                if effort == "none" { "low" } else { effort }
            );
            assert_eq!(body["top_k"], 64);
            assert!(!body.contains_key("chat_template_kwargs"));
        }
        request.reasoning_effort = Some("minimal".into());
        assert!(inner.asked().body(&request, false).is_err());
        request.enable_thinking = Some(false);
        assert_eq!(
            inner.asked().body(&request, false).unwrap()["reasoning_effort"],
            "low"
        );
    }
}
