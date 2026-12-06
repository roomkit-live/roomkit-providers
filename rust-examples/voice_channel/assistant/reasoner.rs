//! A second llama.cpp model works in a task room while the headset stays with the caller.
mod context;
mod weather;

use roomkit::{
    ChannelError, HookExecution, HookOptions, HookTrigger, RoomKit, WaitForIdle,
    WaitForIdleOptions,
    model::{ChannelId, RoomEvent},
    tasks::{DelegateHandler, DelegateHandlerOptions},
};
use roomkit_ai::{
    AiChannel, AiChannelOptions,
    tasks::{SetupDelegationOptions, build_delegate_tool, setup_delegation},
};
use roomkit_providers_llamacpp::{LlamaCpp, LlamaCppConfig};
use std::{sync::Arc, time::Duration};

const FRONT_DESK: &str = "\n\nCall delegate_task with agent reasoner for live weather, including a forecast for another place or day, \
    or an in-depth investigation. Call the tool before speaking. A new city needs a fresh lookup. The weather tool returns today and tomorrow together. Answer ordinary conversation yourself. \
    When the caller trails off, let them finish or ask what they meant. \
    Speak directly to the caller. Results will arrive automatically; keep tool operations out of spoken replies.";
const SPECIALIST: &str = "Solve the assigned task. The caller’s words determine the request. Use a suggested focus \
    only if it matches part of that request. For weather, call get_weather for the requested period and use only that period’s measurements and conditions. \
    If it fails, report the failure. Give only the requested facts in one or two spoken sentences.";

pub(super) fn instructions(prompt: &mut String, language: Option<&str>) {
    prompt.push_str(FRONT_DESK);
    spoken_language(prompt, language);
}

fn spoken_language(prompt: &mut String, language: Option<&str>) {
    if let Some(language) = language {
        prompt.push_str(" Answer in the caller's configured language (");
        prompt.push_str(language);
        prompt.push_str(").");
    }
}

pub(super) fn register(
    kit: &RoomKit,
    assistant: ChannelId,
    model: &str,
    local_caller: bool,
) -> Result<(), ChannelError> {
    let worker = ChannelId::new("reasoner")?;
    let config = LlamaCppConfig::new(model);
    let defaults = AiChannelOptions::default();
    // The first tool round includes downloading and loading the specialist.
    let tool_loop_timeout = defaults
        .tool_loop_timeout
        .map(|budget| budget + config.startup_timeout);
    let llm = LlamaCpp::new(config)?;
    let mut worker_prompt = SPECIALIST.to_owned();
    spoken_language(
        &mut worker_prompt,
        std::env::var("STT_LANGUAGE").ok().as_deref(),
    );
    kit.register_channel(AiChannel::new(
        worker.clone(),
        llm,
        AiChannelOptions {
            system_prompt: Some(worker_prompt),
            enable_thinking: Some(true),
            thinking_budget: Some(512),
            max_tokens: Some(1536),
            tools: vec![weather::tool()?],
            tool_loop_timeout,
            ..defaults
        },
    )?)?;
    if local_caller {
        context::install(kit, &assistant)?;
    }
    connect(kit, assistant, &worker, local_caller)?;
    if tracing::enabled!(target: "voice_channel::latency", tracing::Level::DEBUG) {
        observe(kit)?;
    }
    println!("Background reasoner | llama.cpp | {model} | weather via Open-Meteo");
    Ok(())
}

fn connect(
    kit: &RoomKit,
    assistant: ChannelId,
    worker: &ChannelId,
    local_caller: bool,
) -> Result<(), ChannelError> {
    let handler = DelegateHandler::new(
        kit,
        DelegateHandlerOptions {
            max_conversation: if local_caller {
                context::CONVERSATION_MESSAGES
            } else {
                0
            },
            delivery_strategy: Some(Arc::new(WaitForIdle::new(WaitForIdleOptions {
                buffer: Duration::from_millis(250),
                playback_timeout: Duration::from_secs(120),
            }))),
            ..Default::default()
        },
    );
    let mut tool = build_delegate_tool(&[(
        worker.to_string(),
        Some("Weather and in-depth reasoning".into()),
    )]);
    if local_caller {
        tool.description = "Start a NEW weather lookup for the requested city and date or research an explicit complex question.".into();
        // The example supplies the conversation excerpt and the original utterance.
        if let Some(fields) = tool
            .parameters
            .get_mut("properties")
            .and_then(serde_json::Value::as_object_mut)
        {
            fields.retain(|key, _| matches!(key.as_str(), "agent" | "task"));
        }
    }
    setup_delegation(
        assistant,
        &handler,
        SetupDelegationOptions { tool: Some(tool) },
    )?;
    Ok(())
}

fn observe(kit: &RoomKit) -> Result<(), ChannelError> {
    for (trigger, action) in [
        (HookTrigger::OnTaskDelegated, "delegated"),
        (HookTrigger::OnTaskCompleted, "finished"),
    ] {
        kit.hook(
            trigger,
            move |event: RoomEvent, _| {
                tracing::debug!(target: "voice_channel::latency", action,
                task = event.metadata.get("task_id").and_then(serde_json::Value::as_str),
                status = event.metadata.get("task_status").and_then(serde_json::Value::as_str),
                "Background reasoner");
                std::future::ready(())
            },
            HookOptions {
                execution: HookExecution::Async,
                ..Default::default()
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
