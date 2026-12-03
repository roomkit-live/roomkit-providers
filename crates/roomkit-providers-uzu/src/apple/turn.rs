//! Translation between a RoomKit text turn and Uzu's cumulative chat replies.

use roomkit_ai::{
    AiContentPart, AiContext, AiMessageContent, AiRole, FinishReason, ProviderError, StreamDone,
    StreamEvent, StreamTextDelta, StreamThinkingDelta, schema_for_generate,
};
use roomkit_providers_client::{items::Yielder, reasoning::thinking_switch};
use uzu::{
    session::chat::{ChatSessionStream, ChatSessionStreamChunk},
    types::{
        basic::{ReasoningEffort, SamplingMethod},
        session::chat::{
            ChatMessage, ChatModelCapabilities, ChatReply, ChatReplyConfig, ChatReplyFinishReason,
            ChatRole,
        },
    },
};

use crate::{UzuConfig, error};

pub(super) fn request(
    context: &AiContext,
    config: &UzuConfig,
) -> Result<(Vec<ChatMessage>, ChatReplyConfig), ProviderError> {
    schema_for_generate(context, false, false, "uzu")?;
    if !context.tools.is_empty() {
        return Err(error("The Uzu provider accepts text chat without tools"));
    }
    let mut messages = Vec::with_capacity(context.messages.len() + 1);
    if let Some(prompt) = &context.system_prompt {
        messages.push(ChatMessage::system().with_text(prompt.clone()));
    }
    for message in &context.messages {
        let mut native = match message.role {
            AiRole::System => ChatMessage::system(),
            AiRole::User => ChatMessage::user(),
            AiRole::Assistant => ChatMessage::assistant(),
            AiRole::Tool => return Err(error("Uzu does not accept tool messages")),
        };
        match &message.content {
            AiMessageContent::Text(text) => native = native.with_text(text.clone()),
            AiMessageContent::Parts(parts) => {
                for part in parts {
                    native = match part {
                        AiContentPart::Text(part) => native.with_text(part.text.clone()),
                        AiContentPart::Thinking(part) => {
                            native.with_reasoning(part.thinking.clone())
                        }
                        AiContentPart::Image(_)
                        | AiContentPart::ToolCall(_)
                        | AiContentPart::ToolResult(_) => {
                            return Err(error("Uzu accepts only text and reasoning content"));
                        }
                    }
                }
            }
        }
        messages.push(native);
    }
    if !context.temperature.is_finite() || context.temperature < 0.0 {
        return Err(error("temperature must be finite and nonnegative"));
    }
    let sampling = if context.temperature == 0.0 {
        SamplingMethod::Greedy {}
    } else {
        SamplingMethod::Stochastic {
            temperature: Some(context.temperature),
            top_k: None,
            top_p: None,
            min_p: None,
            repetition_penalty: None,
            suffix_repetition_length: None,
        }
    };
    let limit = context.max_tokens.unwrap_or(config.max_tokens);
    if limit == 0 {
        return Err(error("max_tokens must be positive"));
    }
    let settings = ChatReplyConfig::default()
        .with_token_limit(Some(limit))
        .with_sampling_method(sampling)
        .with_tool_turn_limit(Some(0));
    Ok((messages, settings))
}

// A small model can spend the whole output limit thinking. For interactive
// chat, turn reasoning off by default when the model supports the switch.
pub(super) fn set_reasoning(
    messages: &mut Vec<ChatMessage>,
    context: &AiContext,
    capabilities: &ChatModelCapabilities,
) -> Result<(), ProviderError> {
    let enabled = thinking_switch(context, None);
    let effort = match (enabled, context.reasoning_effort.as_deref()) {
        (Some(false), _) | (None, Some("none" | "disabled")) => ReasoningEffort::Disabled,
        (Some(true), None | Some("none" | "disabled")) => ReasoningEffort::Default,
        (_, Some(level)) => level.parse().map_err(error)?,
        (None, None) if capabilities.supports_disable_reasoning => ReasoningEffort::Disabled,
        (None, None) => return Ok(()),
    };
    if !capabilities.supports_reasoning {
        return if effort == ReasoningEffort::Disabled {
            Ok(())
        } else {
            Err(error("This Uzu model does not support reasoning"))
        };
    }
    if effort == ReasoningEffort::Disabled && !capabilities.supports_disable_reasoning {
        return Err(error("This Uzu model requires reasoning"));
    }
    if let Some(system) = messages
        .first_mut()
        .filter(|m| m.role == (ChatRole::System {}))
    {
        *system = system.with_reasoning_effort(effort);
    } else {
        messages.insert(0, ChatMessage::system().with_reasoning_effort(effort));
    }
    Ok(())
}

fn delta(previous: &mut String, current: Option<String>) -> Result<Option<String>, ProviderError> {
    let current = current.unwrap_or_default();
    let suffix = current
        .strip_prefix(previous.as_str())
        .ok_or_else(|| error("Uzu revised text already emitted in this stream"))?;
    let delta = (!suffix.is_empty()).then(|| suffix.to_owned());
    *previous = current;
    Ok(delta)
}

fn done(reply: &ChatReply, reason: &ChatReplyFinishReason, model: &str) -> StreamDone {
    let finish_reason = match reason {
        ChatReplyFinishReason::Stop => FinishReason::Stop,
        ChatReplyFinishReason::Length | ChatReplyFinishReason::ContextLimitReached => {
            FinishReason::Length
        }
        ChatReplyFinishReason::Cancelled => FinishReason::Error,
        ChatReplyFinishReason::Rejected => FinishReason::Refusal,
        ChatReplyFinishReason::ToolCalls => FinishReason::UnexpectedCall,
    };
    let mut done = StreamDone {
        finish_reason: Some(finish_reason),
        ..Default::default()
    };
    done.metadata.insert("model".into(), model.into());
    for (key, count) in [
        ("input_tokens", reply.stats.tokens_count_input),
        ("output_tokens", reply.stats.tokens_count_output),
        (
            "cache_read_input_tokens",
            reply.stats.tokens_count_input_cached,
        ),
    ] {
        if let Some(count) = count {
            done.usage.insert(key.into(), count.into());
        }
    }
    done
}

pub(super) async fn read(
    stream: &ChatSessionStream,
    model: &str,
    out: &Yielder<Result<StreamEvent, ProviderError>>,
) -> Result<(), ProviderError> {
    let mut thinking = String::new();
    let mut text = String::new();
    while let Some(chunk) = stream.next().await {
        let replies = match chunk {
            ChatSessionStreamChunk::Replies { replies } => replies,
            ChatSessionStreamChunk::Error { error: failure } => return Err(error(failure)),
            ChatSessionStreamChunk::ToolResults { .. } => {
                return Err(error("Unexpected tool result from Uzu"));
            }
        };
        let reply = replies
            .last()
            .ok_or_else(|| error("Uzu produced an empty reply"))?;
        if let Some(piece) = delta(&mut thinking, reply.message.reasoning())? {
            out.give(Ok(StreamEvent::ThinkingDelta(StreamThinkingDelta::new(
                piece,
            ))))
            .await;
        }
        if let Some(piece) = delta(&mut text, reply.message.text())? {
            out.give(Ok(StreamEvent::TextDelta(StreamTextDelta::new(piece))))
                .await;
        }
        if let Some(reason) = &reply.finish_reason {
            out.give(Ok(StreamEvent::Done(done(reply, reason, model))))
                .await;
            return Ok(());
        }
    }
    Err(error("Uzu ended generation without a final reply"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit_ai::{AiMessage, AiRole};
    use uzu::types::basic::SamplingPolicy;

    #[test]
    fn effort_goes_on_the_first_system_message_with_or_without_a_prompt() {
        for prompt in [None, Some("Be brief.".to_owned())] {
            let context = AiContext {
                system_prompt: prompt.clone(),
                messages: vec![AiMessage::new(AiRole::User, "Hello")],
                max_tokens: Some(8),
                temperature: 0.0,
                ..Default::default()
            };
            let (mut messages, config) = request(&context, &UzuConfig::default()).unwrap();
            let capabilities = ChatModelCapabilities {
                supports_reasoning: true,
                supports_disable_reasoning: true,
                reasoning_efforts: vec![],
                supports_tools: false,
                supports_multiple_tool_calls: false,
                requires_tools: false,
            };
            set_reasoning(&mut messages, &context, &capabilities).unwrap();
            assert_eq!(messages.len(), 2);
            let first = messages.first().unwrap();
            assert_eq!(first.role, ChatRole::System {});
            assert_eq!(first.text(), prompt);
            assert_eq!(first.reasoning_effort(), Some(ReasoningEffort::Disabled));
            assert_eq!(messages.last().unwrap().reasoning_effort(), None);
            let explicit = AiContext {
                thinking_budget: Some(128),
                reasoning_effort: Some("none".into()),
                ..context
            };
            let (mut explicit_messages, _) = request(&explicit, &UzuConfig::default()).unwrap();
            set_reasoning(&mut explicit_messages, &explicit, &capabilities).unwrap();
            assert_eq!(
                explicit_messages[0].reasoning_effort(),
                Some(ReasoningEffort::Default)
            );
            assert_eq!(config.token_limit, Some(8));
            assert_eq!(
                config.sampling_policy,
                SamplingPolicy::Custom {
                    method: SamplingMethod::Greedy {}
                }
            );
        }
    }

    #[test]
    fn cumulative_updates_only_emit_the_new_text() {
        let mut previous = String::new();
        for (current, suffix) in [("Qué", Some("Qué")), ("Qué", None), ("Québec", Some("bec"))]
        {
            assert_eq!(
                delta(&mut previous, Some(current.into()))
                    .unwrap()
                    .as_deref(),
                suffix
            );
        }
        assert!(delta(&mut previous, Some("other".into())).is_err());
    }
}
