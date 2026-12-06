//! Translation between a RoomKit turn and Uzu's cumulative chat replies.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use roomkit_ai::{
    AiContentPart, AiContext, AiImagePart, AiMessageContent, AiRole, FinishReason, ProviderError,
    StreamDone, StreamEvent, StreamTextDelta, StreamThinkingDelta, schema_for_generate,
};
use roomkit_providers_client::{items::Yielder, reasoning::thinking_switch};
use uzu::{
    session::chat::{ChatSessionStream, ChatSessionStreamChunk},
    types::{
        basic::{Grammar, ReasoningEffort, ToolCall},
        session::chat::{
            ChatContentBlock, ChatMessage, ChatModelCapabilities, ChatReply, ChatReplyConfig,
            ChatReplyFinishReason, ChatRole,
        },
    },
};

use super::tools::Tools;
use crate::{UzuConfig, error};

fn image_block(image: &AiImagePart) -> Result<ChatContentBlock, ProviderError> {
    let (_, data) = image
        .url
        .split_once(',')
        .filter(|(header, _)| header.starts_with("data:") && header.ends_with(";base64"))
        .ok_or_else(|| {
            error("Uzu requires an inline base64 image. Attach the image bytes as a data URL.")
        })?;
    if data.is_empty() {
        return Err(error("The attached Uzu image is empty"));
    }
    let bytes = STANDARD
        .decode(data)
        .map_err(|_| error("Invalid base64 in the attached Uzu image"))?;
    Ok(ChatContentBlock::Image { bytes })
}

// Uzu accepts images in user messages. Keep parallel tool replies together,
// then present their images in call order before the next conversation message.
fn flush_tool_images(messages: &mut Vec<ChatMessage>, images: &mut Vec<ChatContentBlock>) {
    if !images.is_empty() {
        messages.push(ChatMessage {
            content: std::mem::take(images),
            ..ChatMessage::user()
        });
    }
}

fn chat_messages(context: &AiContext) -> Result<Vec<ChatMessage>, ProviderError> {
    let mut messages = Vec::with_capacity(context.messages.len() + 1);
    if let Some(prompt) = &context.system_prompt {
        messages.push(ChatMessage::system().with_text(prompt.clone()));
    }
    let mut tool_images = Vec::new();
    for message in &context.messages {
        let mut native = match message.role {
            AiRole::System => ChatMessage::system(),
            AiRole::User => ChatMessage::user(),
            AiRole::Assistant => ChatMessage::assistant(),
            AiRole::Tool => ChatMessage::tool(),
        };
        let mut wrote_result = false;
        if matches!(message.content, AiMessageContent::Text(_)) && message.role != AiRole::Tool {
            flush_tool_images(&mut messages, &mut tool_images);
        }
        match &message.content {
            AiMessageContent::Text(text) if message.role == AiRole::Tool => {
                native = native.with_block(ChatContentBlock::ToolCallResult {
                    identifier: message
                        .metadata
                        .get("tool_call_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                    name: message
                        .metadata
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                    value: serde_json::Value::String(text.clone()).into(),
                });
            }
            AiMessageContent::Text(text) => native = native.with_text(text.clone()),
            AiMessageContent::Parts(parts) => {
                for part in parts {
                    if !matches!(part, AiContentPart::ToolResult(_)) {
                        flush_tool_images(&mut messages, &mut tool_images);
                    }
                    native = match part {
                        AiContentPart::Text(part) => {
                            native.content.push(ChatContentBlock::Text {
                                value: part.text.clone(),
                            });
                            continue;
                        }
                        AiContentPart::Thinking(part) => {
                            native.with_reasoning(part.thinking.clone())
                        }
                        AiContentPart::ToolCall(call) => native.with_tool_call(ToolCall {
                            identifier: Some(call.id.clone()),
                            name: call.name.clone(),
                            arguments: serde_json::Value::Object(call.arguments.clone()).into(),
                        }),
                        AiContentPart::Image(image) => {
                            if message.role != AiRole::User {
                                return Err(error(
                                    "Uzu requires image attachments in a user message or tool result",
                                ));
                            }
                            native.content.push(image_block(image)?);
                            continue;
                        }
                        AiContentPart::ToolResult(result) => {
                            let (text, images) = result.split_for_message();
                            if !images.is_empty() {
                                tool_images.push(ChatContentBlock::Text {
                                    value: format!(
                                        "Images from {} (call {}):",
                                        result.name, result.tool_call_id
                                    ),
                                });
                                for image in &images {
                                    tool_images.push(image_block(image)?);
                                }
                            }
                            if !native.content.is_empty() {
                                let next = ChatMessage::for_role(native.role.clone());
                                messages.push(std::mem::replace(&mut native, next));
                            }
                            // RoomKit can group parallel results. Each Uzu tool message
                            // carries the id and name of the call it answers.
                            messages.push(ChatMessage::tool().with_block(
                                ChatContentBlock::ToolCallResult {
                                    identifier: Some(result.tool_call_id.clone()),
                                    name: Some(result.name.clone()),
                                    value: serde_json::Value::String(text).into(),
                                },
                            ));
                            wrote_result = true;
                            continue;
                        }
                    }
                }
            }
        }
        if !wrote_result || !native.content.is_empty() {
            messages.push(native);
        }
    }
    flush_tool_images(&mut messages, &mut tool_images);
    Ok(messages)
}

pub(super) fn request(
    context: &AiContext,
    config: &UzuConfig,
) -> Result<(Vec<ChatMessage>, ChatReplyConfig), ProviderError> {
    let schema = schema_for_generate(context, true, false, "uzu")?;
    let messages = chat_messages(context)?;
    let limit = context.max_tokens.unwrap_or(config.max_tokens);
    if limit == 0 {
        return Err(error("max_tokens must be positive"));
    }
    let settings = super::sampling::settings(context)?
        .with_token_limit(Some(limit))
        .with_grammar(schema.map(|schema| Grammar::JsonSchema {
            schema: serde_json::Value::Object(schema.clone()).to_string(),
        }))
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
    let has_levels = capabilities
        .reasoning_efforts
        .iter()
        .any(|level| !matches!(level, ReasoningEffort::Default | ReasoningEffort::Disabled));
    if !capabilities.supports_disable_reasoning && !has_levels {
        return Ok(()); // The model always reasons, without an adjustable effort.
    }
    let effort = if matches!(effort, ReasoningEffort::Disabled | ReasoningEffort::Default) {
        effort
    } else if has_levels {
        if !capabilities.reasoning_efforts.contains(&effort) {
            return Err(error(format!(
                "Unsupported reasoning effort {effort} for this Uzu model. Available: {:?}",
                capabilities.reasoning_efforts
            )));
        }
        effort
    } else {
        // A toggle-only template enables thinking at its native effort.
        ReasoningEffort::Default
    };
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

fn finish_reason(reason: &ChatReplyFinishReason) -> FinishReason {
    match reason {
        ChatReplyFinishReason::Stop => FinishReason::Stop,
        ChatReplyFinishReason::Length | ChatReplyFinishReason::ContextLimitReached => {
            FinishReason::Length
        }
        ChatReplyFinishReason::Cancelled => FinishReason::Error,
        ChatReplyFinishReason::Rejected => FinishReason::Refusal,
        ChatReplyFinishReason::ToolCalls => FinishReason::ToolCalls,
    }
}

fn done(reply: &ChatReply, finish_reason: FinishReason, model: &str) -> StreamDone {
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
    tools: &Tools<'_>,
    multiple: bool,
    out: &Yielder<Result<StreamEvent, ProviderError>>,
) -> Result<StreamDone, ProviderError> {
    let mut thinking = String::new();
    let mut text = String::new();
    while let Some(chunk) = stream.next().await {
        let replies = match chunk {
            ChatSessionStreamChunk::Replies { replies } => replies,
            ChatSessionStreamChunk::Error { error: failure } => {
                let mut failure = error(failure);
                if failure
                    .message
                    .to_ascii_lowercase()
                    .ends_with("context overflow")
                {
                    failure.message = "The conversation exceeds the Uzu context window".into();
                    failure.context_overflow = Some(true);
                }
                return Err(failure);
            }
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
        let visible = reply.message.text();
        if (reply.finish_reason.is_some()
            || !tools.hold_text(visible.as_deref().unwrap_or_default()))
            && let Some(piece) = delta(&mut text, visible)?
        {
            out.give(Ok(StreamEvent::TextDelta(StreamTextDelta::new(piece))))
                .await;
        }
        if let Some(reason) = &reply.finish_reason {
            let (reason, calls) = tools.finish(&reply.message, finish_reason(reason), multiple);
            for call in calls {
                out.give(Ok(StreamEvent::ToolCall(call))).await;
            }
            return Ok(done(reply, reason, model));
        }
    }
    Err(error("Uzu ended generation without a final reply"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit_ai::{AiMessage, AiRole};
    use uzu::types::basic::{SamplingMethod, SamplingPolicy};

    #[test]
    fn attachments_keep_their_order_and_parallel_tool_images_follow_the_results() {
        use roomkit_ai::{AiTextPart, AiToolResultPart};
        let image = AiImagePart::new("data:image/png;base64,AQID");
        let result = |id: &str| {
            AiMessage::new(
                AiRole::Tool,
                AiMessageContent::Parts(vec![AiContentPart::ToolResult(AiToolResultPart::new(
                    id,
                    "inspect",
                    serde_json::json!([
                        {"type":"image", "url":image.url}
                    ]),
                ))]),
            )
        };
        let context = AiContext {
            messages: vec![
                AiMessage::new(
                    AiRole::User,
                    AiMessageContent::Parts(vec![
                        AiContentPart::Text(AiTextPart::new("before")),
                        AiContentPart::Image(image.clone()),
                        AiContentPart::Text(AiTextPart::new("after")),
                    ]),
                ),
                result("one"),
                result("two"),
                AiMessage::new(AiRole::Assistant, "seen"),
            ],
            ..Default::default()
        };
        let (messages, _) = request(&context, &UzuConfig::default()).unwrap();
        assert_eq!(messages.len(), 5);
        let pixels = ChatContentBlock::Image {
            bytes: vec![1, 2, 3],
        };
        assert_eq!(messages[0].content[1], pixels);
        for (message, id) in messages[1..3].iter().zip(["one", "two"]) {
            assert_eq!(message.role, ChatRole::Tool {});
            assert!(
                matches!(&message.content[..], [ChatContentBlock::ToolCallResult { identifier: Some(call), .. }] if call == id)
            );
        }
        assert_eq!(messages[3].role, ChatRole::User {});
        assert_eq!(messages[3].content.len(), 4);
        assert_eq!(messages[3].content[1], pixels);
        assert_eq!(messages[3].content[3], pixels);
        assert_eq!(messages[4].text().as_deref(), Some("seen"));
    }

    #[test]
    fn invalid_attachments_report_the_problem_without_echoing_image_data() {
        for url in [
            "https://example.org/private",
            "data:image/png;base64,private!",
            "data:image/png;base64,",
        ] {
            let err = image_block(&AiImagePart::new(url)).unwrap_err();
            assert!(!err.message.contains("private"));
        }
    }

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
    fn reasoning_uses_the_levels_the_model_advertises() {
        let mut capabilities = ChatModelCapabilities {
            supports_reasoning: true,
            supports_disable_reasoning: false,
            reasoning_efforts: vec![ReasoningEffort::Low, ReasoningEffort::XHigh],
            supports_tools: false,
            supports_multiple_tool_calls: false,
            requires_tools: false,
        };
        let apply = |level: &str, caps: &ChatModelCapabilities| {
            let ctx = AiContext {
                reasoning_effort: Some(level.into()),
                ..Default::default()
            };
            let mut messages = vec![];
            set_reasoning(&mut messages, &ctx, caps)?;
            Ok::<_, ProviderError>(messages.first().and_then(ChatMessage::reasoning_effort))
        };
        assert_eq!(
            apply("xhigh", &capabilities).unwrap(),
            Some(ReasoningEffort::XHigh)
        );
        assert!(apply("high", &capabilities).is_err());
        assert!(apply("none", &capabilities).is_err());
        capabilities.reasoning_efforts.clear();
        assert_eq!(apply("high", &capabilities).unwrap(), None);
        capabilities.supports_disable_reasoning = true;
        assert_eq!(
            apply("high", &capabilities).unwrap(),
            Some(ReasoningEffort::Default)
        );
        capabilities.supports_reasoning = false;
        assert!(apply("low", &capabilities).is_err());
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
