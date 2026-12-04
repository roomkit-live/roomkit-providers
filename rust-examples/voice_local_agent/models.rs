//! Select the provider for each route independently in the example's JSON file.
use roomkit::ChannelError;
use roomkit_ai::DynAiProvider;
use roomkit_providers_anthropic::{Anthropic, AnthropicConfig};
use roomkit_providers_llamacpp::{LlamaCpp, LlamaCppConfig};
use roomkit_providers_openai::{OpenAi, OpenAiConfig};
use serde::Deserialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) const DEFAULT_INSTRUCTIONS: &str = "Choose simple for greetings, direct factual lookups and recalling things already said. Choose complex for advice, explanations, diagnosis, comparisons, planning or conclusions drawn from context, even when the request is short or does not explicitly ask for reasoning.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RoutingConfig {
    simple: ModelConfig,
    complex: ModelConfig,
    instructions: Option<String>,
    reasoning_effort: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "provider", rename_all = "lowercase", deny_unknown_fields)]
enum ModelConfig {
    Anthropic {
        model: String,
    },
    Openai {
        model: String,
    },
    Llamacpp {
        model: String,
        binary: Option<PathBuf>,
        gpu_layers: Option<u32>,
    },
}

impl ModelConfig {
    fn build(
        self,
        key: &impl Fn(&str) -> Result<String, ChannelError>,
    ) -> Result<Arc<dyn DynAiProvider>, ChannelError> {
        let model = match &self {
            Self::Anthropic { model } | Self::Openai { model } | Self::Llamacpp { model, .. } => {
                model
            }
        };
        if model.trim().is_empty() {
            return Err("model must not be empty".into());
        }
        match self {
            Self::Anthropic { model } => Ok(Arc::new(Anthropic::new(AnthropicConfig::new(
                key("ANTHROPIC_API_KEY")?,
                model,
            ))?)),
            Self::Openai { model } => Ok(Arc::new(OpenAi::new(OpenAiConfig::new(
                key("OPENAI_API_KEY")?,
                model,
            ))?)),
            Self::Llamacpp {
                model,
                binary,
                gpu_layers,
            } => {
                let mut config = LlamaCppConfig::new(model);
                config.binary = binary;
                config.gpu_layers = gpu_layers;
                Ok(Arc::new(LlamaCpp::new(config)?))
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct Models {
    pub simple: Arc<dyn DynAiProvider>,
    pub complex: Arc<dyn DynAiProvider>,
    pub reasoning_effort: Option<String>,
}

impl Models {
    pub(super) async fn close(&self) {
        self.simple.dyn_close().await;
        self.complex.dyn_close().await;
    }
}

impl RoutingConfig {
    pub(super) fn read(path: &Path) -> Result<(Models, String), ChannelError> {
        let load = || -> Result<_, ChannelError> {
            let config: Self = serde_json::from_slice(&fs::read(path)?)?;
            config.build(&|name| env::var(name).map_err(|err| format!("{name}: {err}").into()))
        };
        load().map_err(|e| format!("routing config {}: {e}", path.display()).into())
    }

    fn build(
        self,
        key: &impl Fn(&str) -> Result<String, ChannelError>,
    ) -> Result<(Models, String), ChannelError> {
        let instructions = self
            .instructions
            .unwrap_or_else(|| DEFAULT_INSTRUCTIONS.into());
        if instructions.trim().is_empty() {
            return Err("routing instructions must not be empty".into());
        }
        if self
            .reasoning_effort
            .as_ref()
            .is_some_and(|s| s.trim().is_empty())
        {
            return Err("reasoning_effort must not be empty".into());
        }
        let models = Models {
            reasoning_effort: self.reasoning_effort,
            simple: self
                .simple
                .build(key)
                .map_err(|e| format!("simple route: {e}"))?,
            complex: self
                .complex
                .build(key)
                .map_err(|e| format!("complex route: {e}"))?,
        };
        Ok((models, instructions))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[tokio::test]
    async fn mixed_routes_read_only_the_credentials_of_selected_providers()
    -> Result<(), ChannelError> {
        let mut config: RoutingConfig = serde_json::from_str(include_str!("routing.local.json"))?;
        config.reasoning_effort = Some("low".into());
        let keys = RefCell::new(Vec::new());
        let (models, instructions) = config.build(&|name| {
            keys.borrow_mut().push(name.to_owned());
            Ok("test".into())
        })?;
        assert_eq!(*keys.borrow(), ["ANTHROPIC_API_KEY"]);
        assert_eq!(models.simple.dyn_model_name(), "/path/to/chat-model.gguf");
        assert_eq!(models.complex.dyn_model_name(), "claude-sonnet-5-5");
        assert!(instructions.contains("implicit requests"));
        assert_eq!(models.reasoning_effort.as_deref(), Some("low"));
        models.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn openai_can_be_the_simple_route_and_a_local_model_the_complex_route()
    -> Result<(), ChannelError> {
        let config: RoutingConfig = serde_json::from_str(
            r#"{"simple":{"provider":"openai","model":"chat"},"complex":{"provider":"llamacpp","model":"local.gguf"}}"#,
        )?;
        let (models, instructions) = config.build(&|name| {
            assert_eq!(name, "OPENAI_API_KEY");
            Ok("test".into())
        })?;
        assert_eq!(models.simple.dyn_model_name(), "chat");
        assert_eq!(models.complex.dyn_model_name(), "local.gguf");
        assert_eq!(instructions, DEFAULT_INSTRUCTIONS);
        assert!(models.reasoning_effort.is_none());
        models.close().await;
        Ok(())
    }

    #[test]
    fn invalid_route_identifies_its_slot_before_opening_a_provider() -> Result<(), ChannelError> {
        let config: RoutingConfig = serde_json::from_str(
            r#"{"simple":{"provider":"openai","model":" "},"complex":{"provider":"llamacpp","model":"local.gguf"}}"#,
        )?;
        let error = config
            .build(&|_| panic!("unexpected key lookup"))
            .err()
            .ok_or("expected an error")?;
        assert!(
            error
                .to_string()
                .contains("simple route: model must not be empty")
        );
        Ok(())
    }
}
