//! Select the background model independently from the headset model.
use roomkit::{ChannelError, RoomKit, model::ChannelId};
use roomkit_ai::{AiChannel, AiChannelOptions};
use roomkit_providers_llamacpp::{LlamaCpp, LlamaCppConfig};
use std::env;

pub(in crate::assistant) enum Specialist {
    Local(String),
    Anthropic(String),
    Meta(String),
}

impl Specialist {
    pub(in crate::assistant) fn configured() -> Result<Option<Self>, ChannelError> {
        Self::select(
            env::var("VOICE_REASONING_PROVIDER").ok().as_deref(),
            env::var("VOICE_REASONING_MODEL").ok(),
        )
    }

    fn select(provider: Option<&str>, model: Option<String>) -> Result<Option<Self>, ChannelError> {
        if provider.is_none() && model.is_none() {
            return Ok(None);
        }
        let selected = match provider.unwrap_or("llamacpp") {
            "llamacpp" => Self::Local(model.unwrap_or_else(|| "Qwen/Qwen3-4B-GGUF:Q4_K_M".into())),
            "anthropic" => Self::Anthropic(model.unwrap_or_else(|| "claude-sonnet-5-5".into())),
            "meta" => Self::Meta(model.unwrap_or_else(|| "muse-spark-1.3".into())),
            _ => return Err("VOICE_REASONING_PROVIDER must be llamacpp, anthropic or meta".into()),
        };
        Ok(Some(selected))
    }

    pub(super) fn register(
        &self,
        kit: &RoomKit,
        worker: ChannelId,
        mut options: AiChannelOptions,
    ) -> Result<(), ChannelError> {
        options.enable_thinking = Some(true);
        match self {
            Self::Local(model) => {
                let config = LlamaCppConfig::new(model);
                // The first round can include the model download and server startup.
                options.tool_loop_timeout = options
                    .tool_loop_timeout
                    .map(|t| t + config.startup_timeout);
                options.thinking_budget = Some(512);
                options.max_tokens = Some(1536);
                kit.register_channel(AiChannel::new(worker, LlamaCpp::new(config)?, options)?)?;
                println!("Background reasoner | llama.cpp | {model} | weather via Open-Meteo");
            }
            Self::Meta(model) => {
                // Muse counts reasoning and the spoken answer against the same output limit.
                options.max_tokens = Some(8192);
                options.reasoning_effort = Some("medium".into());
                kit.register_channel(AiChannel::new(
                    worker,
                    crate::assistant::muse(model)?,
                    options,
                )?)?;
                println!(
                    "Background reasoner | Meta | {model} | effort medium | weather via Open-Meteo"
                );
            }
            Self::Anthropic(model) => {
                options.reasoning_effort = Some("medium".into());
                kit.register_channel(AiChannel::new(
                    worker,
                    crate::assistant::anthropic(model)?,
                    options,
                )?)?;
                println!(
                    "Background reasoner | Anthropic | {model} | thinking on, effort medium | weather via Open-Meteo"
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_without_a_provider_keeps_the_local_specialist() -> Result<(), ChannelError> {
        assert!(Specialist::select(None, None)?.is_none());
        assert!(
            matches!(Specialist::select(None, Some("local.gguf".into()))?, Some(Specialist::Local(model)) if model == "local.gguf")
        );
        assert!(
            matches!(Specialist::select(Some("anthropic"), None)?, Some(Specialist::Anthropic(model)) if model == "claude-sonnet-5-5")
        );
        assert!(
            matches!(Specialist::select(Some("anthropic"), Some("custom".into()))?, Some(Specialist::Anthropic(model)) if model == "custom")
        );
        assert!(
            matches!(Specialist::select(Some("meta"), None)?, Some(Specialist::Meta(model)) if model == "muse-spark-1.3")
        );
        assert!(Specialist::select(Some("unknown"), None).is_err());
        Ok(())
    }
}
