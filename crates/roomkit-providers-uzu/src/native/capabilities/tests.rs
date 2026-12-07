use super::*;
use crate::{Uzu, UzuConfig};
use roomkit_ai::{
    AiContentPart, AiMessage, AiProvider, AiRole, AiTool, AiToolCallPart, AiToolResultPart,
};

fn request(base: &str, rules: &str) -> AiContext {
    let prompt = format!("{base}{rules}");
    let mut ctx = AiContext {
        system_prompt: Some(prompt.clone()),
        tools: vec![AiTool::new("read_stored_result", "Read an archived result by ID").unwrap()],
        enable_thinking: Some(false),
        max_tokens: Some(128),
        ..Default::default()
    };
    ctx.metadata.insert(
        "capability_prompt".into(),
        json!({"channel":"test-agent","start":base.len(),"end":prompt.len(),"sha256":hash(prompt.as_bytes())}),
    );
    ctx.metadata
        .insert("uzu_session_id".into(), "synthetic-capability-test".into());
    ctx
}

fn native(ctx: &AiContext) -> (Vec<ChatMessage>, Capabilities, Tools) {
    let (mut messages, _) = crate::native::turn::request(ctx, &UzuConfig::default()).unwrap();
    let current = Capabilities::prepare(ctx, &mut messages).unwrap();
    let tools = Tools::for_request(&ctx.tools, &mut messages, true);
    (messages, current, tools)
}

#[test]
fn changes_extend_only_the_matching_authoritative_conversation() {
    let mut ctx = request("Règles fixes.", "Catalogue.");
    ctx.messages.push(AiMessage::new(AiRole::User, "hello"));
    let (mut old, cap, _) = native(&ctx);
    let replay = Replay::cold(&mut old, Some(&cap));
    old.push(ChatMessage::assistant().with_text("hi".into()));
    let bytes = serde_json::to_vec(&replay).unwrap();
    let mut next = request("Règles fixes.", "Skill rules.");
    next.tools
        .push(AiTool::new("mcp__demo__weather", "Get the weather").unwrap());
    next.messages = ctx.messages;
    next.messages.extend([
        AiMessage::new(AiRole::Assistant, "hi"),
        AiMessage::new(AiRole::User, "weather?"),
    ]);
    let (mut sent, cap, tools) = native(&next);
    let mut replay: Replay = serde_json::from_slice(&bytes).unwrap();
    replay
        .extend(&mut sent, old.clone(), &tools, Some(&cap))
        .unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].role, ChatRole::System {});
    let update = sent[0].text().unwrap();
    assert!(
        update.contains("Skill rules.")
            && serde_json::to_string(&sent[0].tool_namespaces())
                .unwrap()
                .contains("mcp__demo__weather")
    );
    old.extend(sent);
    old.push(ChatMessage::assistant().with_text("sunny".into()));
    next.messages.extend([
        AiMessage::new(AiRole::Assistant, "sunny"),
        AiMessage::new(AiRole::User, "thanks"),
    ]);
    let (mut sent, cap, tools) = native(&next);
    replay
        .extend(&mut sent, old.clone(), &tools, Some(&cap))
        .unwrap();
    assert_eq!(sent, [ChatMessage::user().with_text("thanks".into())]);
    // Revocations replace the entire native catalogue. A different reader or
    // different immutable instructions must never inherit this conversation.
    next.tools.pop();
    let (mut revoked, cap, tools) = native(&next);
    replay
        .extend(&mut revoked, old.clone(), &tools, Some(&cap))
        .unwrap();
    let definitions = serde_json::to_string(&revoked[0].tool_namespaces()).unwrap();
    assert!(definitions.contains("read_stored_result"));
    assert!(!definitions.contains("mcp__demo__weather"));
    let mut other = request("Different operator instructions.", "Skill rules.");
    other.messages = next.messages.clone();
    let (mut sent, cap, tools) = native(&other);
    assert!(
        replay
            .extend(&mut sent, old.clone(), &tools, Some(&cap))
            .is_err()
    );
    next.metadata.get_mut("capability_prompt").unwrap()["channel"] = "other-agent".into();
    let (mut sent, cap, tools) = native(&next);
    assert!(
        replay
            .extend(&mut sent, old.clone(), &tools, Some(&cap))
            .is_err()
    );
    next.metadata.get_mut("capability_prompt").unwrap()["channel"] = "test-agent".into();
    next.messages[0] = AiMessage::new(AiRole::User, "edited");
    let (mut sent, cap, tools) = native(&next);
    assert!(replay.extend(&mut sent, old, &tools, Some(&cap)).is_err());
    next.system_prompt = Some("A hook replaced the system prompt".into());
    assert!(Capabilities::prepare(&next, &mut vec![]).is_none());
}

#[test]
fn removing_a_tool_keeps_its_original_typed_history() {
    use uzu::types::basic::ToolCall;
    let mut ctx = request("Policy", "Catalogue.");
    let mut old_tool = AiTool::new("mcp__test__sample", "Read a sample").unwrap();
    old_tool.parameters = json!({"properties":{"count":{"type":"integer"}}});
    ctx.tools.push(old_tool);
    ctx.messages.push(AiMessage::new(AiRole::User, "Sample"));
    let (mut stored, cap, _) = native(&ctx);
    let mut replay = Replay::cold(&mut stored, Some(&cap));
    let call = |count: Value| ToolCall {
        identifier: Some("id".into()),
        name: "mcp__test__sample".into(),
        arguments: json!({"count":count}).into(),
    };
    stored.push(ChatMessage::assistant().with_tool_call(call(json!("5"))));
    replay.tool_replies.push(2);
    ctx.tools.pop();
    let (mut next, cap, tools) = native(&ctx);
    next.push(ChatMessage::assistant().with_tool_call(call(json!(5))));
    next.push(ChatMessage::tool().with_text("result".into()));
    let mut edited = next.clone();
    edited[2] = ChatMessage::assistant().with_tool_call(call(json!(6)));
    assert!(
        replay
            .extend(&mut edited, stored.clone(), &tools, Some(&cap))
            .is_err()
    );
    replay
        .extend(&mut next, stored, &tools, Some(&cap))
        .unwrap();
    assert_eq!(next.len(), 2);
}

#[tokio::test]
#[ignore = "requires a locally installed Qwen4 checkpoint"]
async fn local_qwen4_reuses_a_checkpoint_and_calls_a_new_function() {
    let dir = tempfile::tempdir().unwrap();
    let config = UzuConfig {
        model: "trymirai/Qwen4-35B-A3B-M".into(),
        checkpoint_dir: Some(dir.path().into()),
        context_window: Some(8192),
        download_missing: false,
        ..Default::default()
    };
    let first = Uzu::new(config.clone()).unwrap();
    let base = "Use the tools and instructions supplied by the application.";
    let mut ctx = request(base, "");
    ctx.messages.push(AiMessage::new(
        AiRole::User,
        "Reply with the single word READY.",
    ));
    let response = first.generate(&ctx).await.unwrap();
    assert_ne!(response.content.trim(), "");
    ctx.messages
        .push(AiMessage::new(AiRole::Assistant, response.content));
    first.close().await;
    drop(first);

    let provider = Uzu::new(config).unwrap();
    let mut next = request(base, "\n\nFor a weather report, call the weather tool.");
    next.tools
        .push(AiTool::new("mcp__demo__weather", "Get the local weather, no arguments.").unwrap());
    next.messages = ctx.messages;
    next.messages
        .push(AiMessage::new(AiRole::User, "Call mcp__demo__weather now."));
    let response = provider.generate(&next).await.unwrap();
    eprintln!(
        "restored request: {:?} {:?}",
        response.usage,
        response.metadata.get("uzu_checkpoint_restore")
    );
    assert!(response.metadata.contains_key("uzu_checkpoint_restore"));
    assert!(response.usage["cache_read_input_tokens"].as_u64().unwrap() > 0);
    assert_eq!(response.tool_calls.len(), 1, "{:?}", response.finish_reason);
    let call = &response.tool_calls[0];
    assert_eq!(call.name, "mcp__demo__weather");
    let mut part = AiToolCallPart::new(&call.id, &call.name);
    part.arguments = call.arguments.clone();
    let mut parts = vec![];
    if !response.content.is_empty() {
        parts.push(AiContentPart::Text(roomkit_ai::AiTextPart::new(
            response.content,
        )));
    }
    parts.push(AiContentPart::ToolCall(part));
    next.messages.push(AiMessage::new(AiRole::Assistant, parts));
    next.messages.push(AiMessage::new(
        AiRole::Tool,
        vec![AiContentPart::ToolResult(AiToolResultPart::new(
            &call.id,
            &call.name,
            "Sunny".to_owned(),
        ))],
    ));
    let response = provider.generate(&next).await.unwrap();
    eprintln!(
        "tool follow-up: {:?} {:?}",
        response.usage,
        response.metadata.get("uzu_cache_miss")
    );
    assert!(response.usage["cache_read_input_tokens"].as_u64().unwrap() > 0);
    assert_ne!(response.content.trim(), "");
}
