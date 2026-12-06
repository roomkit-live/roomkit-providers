//! Select the chat model independently of recognition and synthesis.
mod playback;
mod playback_marks;
#[cfg(test)]
mod playback_room;
mod reasoner;

use roomkit::{
    ChannelError, RoomKit,
    model::{ChannelId, RetryPolicy},
};
use roomkit_ai::{AiChannel, AiChannelOptions};
use roomkit_ai::{
    ToolEntry,
    tasks::{TaskStatusTool, TaskStatusToolOptions},
};
use roomkit_providers_anthropic::{Anthropic, AnthropicConfig};
use roomkit_providers_llamacpp::{LlamaCpp, LlamaCppConfig};
use std::{env, sync::Arc, time::Instant};

const VOICE_PROMPT: &str = "Reply briefly in the caller's language, in sentences that sound natural \
    when spoken aloud. Use short clauses and pause between list items. Give only the answer to the caller.";
const LOCAL_MODEL: &str = "LiquidAI/LFM3-1.7B-GGUF:Q4_K_M";

pub(super) async fn register(kit: &RoomKit, id: ChannelId) -> Result<(), ChannelError> {
    let provider = env::var("LLM_PROVIDER").unwrap_or_else(|_| "llamacpp".into());
    let note = env::var("VOICE_CUT_NOTE").unwrap_or_else(|_| {
        if provider == "llamacpp" {
            "brief"
        } else {
            "full"
        }
        .into()
    });
    let specialist = env::var("VOICE_REASONING_MODEL").ok();
    let mut prompt = playback::configure(kit, &id, &note)?;
    if specialist.is_some() {
        reasoner::instructions(&mut prompt, env::var("STT_LANGUAGE").ok().as_deref());
    }
    let options = AiChannelOptions {
        system_prompt: Some(prompt),
        ..Default::default()
    };
    match provider.as_str() {
        "llamacpp" => {
            let model = env::var("LLM_MODEL").unwrap_or_else(|_| LOCAL_MODEL.into());
            println!("LLM | llama.cpp | loading {model}");
            let started = Instant::now();
            let llm = LlamaCpp::new(LlamaCppConfig::new(model))?;
            llm.start().await?;
            println!(
                "Local LLM ready in {} ms (thinking off, budget 0 tokens)",
                started.elapsed().as_millis()
            );
            let options = AiChannelOptions {
                tools: specialist
                    .iter()
                    .map(|_| {
                        ToolEntry::Tool(Arc::new(TaskStatusTool::new(
                            kit,
                            TaskStatusToolOptions::default(),
                        )))
                    })
                    .collect(),
                temperature: 0.1,
                // A dropped local generation may be retried before it emits anything.
                retry_policy: specialist.as_ref().map(|_| RetryPolicy {
                    max_retries: 1,
                    base_delay_seconds: 0.1,
                    ..Default::default()
                }),
                enable_thinking: Some(false),
                thinking_budget: Some(0),
                ..options
            };
            kit.register_channel(AiChannel::new(id.clone(), llm, options)?)?;
        }
        "anthropic" => {
            let model = env::var("LLM_MODEL").unwrap_or_else(|_| "claude-haiku-5-5".into());
            let key = env::var("ANTHROPIC_API_KEY")
                .map_err(|_| "set ANTHROPIC_API_KEY when LLM_PROVIDER=anthropic")?;
            let llm = Anthropic::new(AnthropicConfig::new(key, &model))?;
            println!("LLM | Anthropic | {model}");
            let options = AiChannelOptions {
                reasoning_effort: Some("low".into()),
                ..options
            };
            kit.register_channel(AiChannel::new(id.clone(), llm, options)?)?;
        }
        _ => {
            return Err(
                format!("unknown LLM_PROVIDER '{provider}'; use llamacpp or anthropic").into(),
            );
        }
    }
    if let Some(model) = specialist {
        reasoner::register(kit, id, &model, provider == "llamacpp")?;
    }
    Ok(())
}
