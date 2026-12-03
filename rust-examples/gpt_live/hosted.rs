//! OpenAI settings shared by the GPT-Live examples.
use roomkit::ChannelError;
use roomkit_providers_openai::live::{HostedReasoning, OpenAiLiveConfig};
use std::env;

pub(super) fn config() -> Result<OpenAiLiveConfig, ChannelError> {
    let key = env::var("OPENAI_API_KEY")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or("set OPENAI_API_KEY in the server environment before starting the call")?;
    let backend = env::var("OPENAI_REASONING_MODEL").unwrap_or_else(|_| "gpt-5.6-terra".to_owned());
    let mut config = OpenAiLiveConfig::hosted(key, HostedReasoning::new(backend));
    if let Ok(model) = env::var("OPENAI_LIVE_MODEL") {
        config.model = model;
    }
    Ok(config)
}
