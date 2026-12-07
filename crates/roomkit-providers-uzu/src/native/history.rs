//! Match a room's authoritative transcript before continuing a native chat session.
use uzu::types::session::chat::{ChatContentBlock, ChatMessage, ChatRole};

use super::tools::Tools;

/// The first incompatible message or native content block. Keep this diagnostic
/// structural: messages can contain credentials, tool arguments and screenshots.
pub(super) fn check_extension<'a>(
    request: &[ChatMessage],
    history: &[ChatMessage],
    tool_replies: &[usize],
    tools_at: impl Fn(usize) -> Option<&'a Tools>,
) -> Result<(), serde_json::Value> {
    use serde_json::json;

    if history.is_empty() || request.len() <= history.len() {
        return Err(
            json!({"reason": "not_an_extension", "stored": history.len(), "sent": request.len()}),
        );
    }
    for (index, (stored, sent)) in history.iter().zip(request).enumerate() {
        if stored.role != sent.role {
            return Err(
                json!({"reason":"role", "message":index, "stored":role_kind(&stored.role), "sent":role_kind(&sent.role)}),
            );
        }
        if stored.metadata != sent.metadata {
            return Err(json!({"reason":"message_metadata", "message":index}));
        }
        // As in Uzu's chat server, an echoed assistant reply may omit its reasoning.
        let omit_reasoning =
            sent.role == ChatRole::Assistant {} && !sent.content.iter().any(is_reasoning);
        let mut echoed = sent.content.iter();
        for (part, original) in stored
            .content
            .iter()
            .filter(|b| !(omit_reasoning && is_reasoning(b)))
            .enumerate()
        {
            let echo = echoed.next();
            if echo == Some(original) {
                continue;
            }
            // The session keeps the model's markup. RoomKit echoes our schema-typed call.
            // Only replies we actually generated may differ in this way.
            if let (
                ChatContentBlock::ToolCall { value },
                Some(ChatContentBlock::ToolCall { value: typed }),
            ) = (original, echo)
                && tool_replies.binary_search(&index).is_ok()
                && tools_at(index).is_some_and(|tools| tools.typed_call(value) == *typed)
            {
                continue;
            }
            return Err(
                json!({"reason":"content", "message":index, "part":part, "role":role_kind(&stored.role),
                "stored":original.get_type(), "sent":echo.map(ChatContentBlock::get_type)}),
            );
        }
        if let Some(extra) = echoed.next() {
            return Err(
                json!({"reason":"content", "message":index, "part":sent.content.len() - echoed.len() - 1,
                "role":role_kind(&stored.role), "stored":null, "sent":extra.get_type()}),
            );
        }
    }
    Ok(())
}

fn role_kind(role: &ChatRole) -> &str {
    match role {
        ChatRole::User {} => "user",
        ChatRole::Assistant {} => "assistant",
        ChatRole::System {} => "system",
        ChatRole::Developer {} => "developer",
        ChatRole::Tool {} => "tool",
        ChatRole::Custom { .. } => "custom",
    }
}

fn is_reasoning(block: &ChatContentBlock) -> bool {
    matches!(block, ChatContentBlock::Reasoning { .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_omitted_assistant_reasoning_may_differ_on_a_continuation() {
        let tools = Tools::declare(&[], &mut Vec::new());
        let matches = |request: &[ChatMessage], history: &[ChatMessage]| {
            check_extension(request, history, &[], |_| Some(&tools)).is_ok()
        };
        let q = ChatMessage::user().with_text("How many?".into());
        let plain = ChatMessage::assistant().with_text("Two".into());
        let reply = ChatMessage::assistant()
            .with_reasoning("Count.".into())
            .with_text("Two".into());
        let history = [q.clone(), reply.clone()];
        assert!(matches(&[q.clone(), plain, q.clone()], &history));
        assert!(matches(&[q.clone(), reply.clone(), q.clone()], &history));
        assert!(!matches(&history, &history));
        for changed in [
            ChatMessage::assistant().with_text("Three".into()),
            ChatMessage::assistant()
                .with_reasoning("Changed".into())
                .with_text("Two".into()),
            ChatMessage::user().with_text("Two".into()),
        ] {
            assert!(!matches(&[q.clone(), changed, q.clone()], &history));
        }
        assert!(!matches(
            &[ChatMessage::user().with_text("Edited".into()), reply, q],
            &history
        ));
    }

    #[test]
    fn a_miss_identifies_the_first_changed_block_without_its_contents() {
        let tools = Tools::declare(&[], &mut Vec::new());
        let q = ChatMessage::user().with_text("private input".into());
        let stored = ChatMessage::assistant()
            .with_reasoning("private thought".into())
            .with_text("private answer".into());
        let sent = ChatMessage::assistant().with_text("different answer".into());
        let miss = check_extension(&[q.clone(), sent, q.clone()], &[q, stored], &[], |_| {
            Some(&tools)
        });
        assert_eq!(
            miss,
            Err(serde_json::json!({
                "reason":"content", "message":1, "part":0, "role":"assistant", "stored":"text", "sent":"text"
            }))
        );
    }

    #[test]
    fn only_generated_tool_replies_may_echo_schema_typed_arguments() {
        use roomkit_ai::AiTool;
        use serde_json::json;
        use uzu::types::basic::ToolCall;

        let mut lookup = AiTool::new("lookup", "Read a sample").unwrap();
        lookup.parameters = json!({"properties": {
            "timeout_ms": {"type": "integer"}, "label": {"type": "string"}
        }});
        let definitions = [lookup];
        let tools = Tools::declare(&definitions, &mut Vec::new());
        let call = |id: &str, name: &str, arguments: serde_json::Value| {
            ChatMessage::assistant().with_tool_call(ToolCall {
                identifier: Some(id.to_owned()),
                name: name.to_owned(),
                arguments: arguments.into(),
            })
        };
        let raw = call("id", "lookup", json!({"timeout_ms":"30000", "label":"003"}));
        let typed = call("id", "lookup", json!({"timeout_ms":30000, "label":"003"}));
        let query = ChatMessage::user().with_text("Lookup".into());
        let result = ChatMessage::tool().with_text("Sample found".into());
        let history = [query.clone(), raw.clone(), result.clone()];
        let matches = |echo, indexes: &[usize]| {
            check_extension(
                &[query.clone(), echo, result.clone(), query.clone()],
                &history,
                indexes,
                |_| Some(&tools),
            )
            .is_ok()
        };
        assert!(matches(raw, &[]));
        assert!(matches(typed.clone(), &[1]));
        assert!(!matches(typed, &[]));
        for changed in [
            call("id", "lookup", json!({"timeout_ms":30001, "label":"003"})),
            call("id", "lookup", json!({"timeout_ms":30000, "label":3})),
            call("id", "lookup", json!({"timeout_ms":30000})),
            call(
                "other",
                "lookup",
                json!({"timeout_ms":30000, "label":"003"}),
            ),
            call("id", "other", json!({"timeout_ms":30000, "label":"003"})),
            ChatMessage::assistant(),
        ] {
            assert!(!matches(changed, &[1]));
        }
    }
}
