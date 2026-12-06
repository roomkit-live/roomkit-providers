//! Match a room's authoritative transcript before continuing a native chat session.
use uzu::types::session::chat::{ChatContentBlock, ChatMessage, ChatRole};

use super::tools::Tools;

pub(super) fn extends(
    request: &[ChatMessage],
    history: &[ChatMessage],
    tool_replies: &[usize],
    tools: &Tools<'_>,
) -> bool {
    if history.is_empty() || request.len() <= history.len() {
        return false;
    }
    for (index, (stored, sent)) in history.iter().zip(request).enumerate() {
        if stored.role != sent.role || stored.metadata != sent.metadata {
            return false;
        }
        // As in Uzu's chat server, an echoed assistant reply may omit its reasoning.
        let omit_reasoning =
            sent.role == ChatRole::Assistant {} && !sent.content.iter().any(is_reasoning);
        let mut echoed = sent.content.iter();
        for original in stored
            .content
            .iter()
            .filter(|b| !(omit_reasoning && is_reasoning(b)))
        {
            let Some(echo) = echoed.next() else {
                return false;
            };
            if original == echo {
                continue;
            }
            // The session keeps the model's markup. RoomKit echoes our schema-typed call.
            // Only replies we actually generated may differ in this way.
            if let (
                ChatContentBlock::ToolCall { value },
                ChatContentBlock::ToolCall { value: typed },
            ) = (original, echo)
                && tool_replies.binary_search(&index).is_ok()
                && tools.typed_call(value) == *typed
            {
                continue;
            }
            return false;
        }
        if echoed.next().is_some() {
            return false;
        }
    }
    true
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
            extends(request, history, &[], &tools)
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
            extends(
                &[query.clone(), echo, result.clone(), query.clone()],
                &history,
                indexes,
                &tools,
            )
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
