//! Uzu describes functions in a developer message. RoomKit owns their execution.

use roomkit_ai::{AiTool, AiToolCall, CallIds, FinishReason, StreamToolCall, declared_parameters};
use uzu::{
    session::chat::{
        UNPARSED_ARGUMENTS_KEY,
        tool_call::{ToolParameterTypes, coerce_tool_call},
    },
    types::{
        basic::{ToolCall, ToolDescription, ToolFunction, ToolNamespace},
        session::chat::{ChatContentBlock, ChatMessage, ChatRole},
    },
};

pub(super) struct Tools<'a> {
    declarations: &'a [AiTool],
    types: ToolParameterTypes,
}

impl<'a> Tools<'a> {
    pub(super) fn declare(tools: &'a [AiTool], messages: &mut Vec<ChatMessage>) -> Self {
        let functions: Vec<_> = tools
            .iter()
            .map(|tool| ToolFunction {
                name: tool.name.clone(),
                description: tool.description.clone(),
                parameters: Some(declared_parameters(Some(&tool.parameters)).into()),
                return_definition: None,
            })
            .collect();
        let types = ToolParameterTypes::from_parameters(
            functions
                .iter()
                .filter_map(|f| f.parameters.as_ref().map(|p| (f.name.as_str(), p))),
        );
        if !functions.is_empty() {
            let namespace = ToolNamespace {
                name: "functions".to_owned(),
                description: None,
                tools: functions
                    .into_iter()
                    .map(|tool_function| ToolDescription::Function { tool_function })
                    .collect(),
            };
            let position = messages
                .iter()
                .take_while(|m| m.role == (ChatRole::System {}))
                .count();
            messages.insert(
                position,
                ChatMessage::developer().with_tool_namespaces(vec![namespace]),
            );
        }
        Self {
            declarations: tools,
            types,
        }
    }

    // Some encodings first stream a bare JSON object as text, then replace
    // it with a call. Emit that prefix only once its final role is known.
    pub(super) fn hold_text(&self, text: &str) -> bool {
        let trimmed = text.trim_start();
        !self.declarations.is_empty() && (trimmed.is_empty() || trimmed.starts_with('{'))
    }

    pub(super) fn typed_call(&self, call: &ToolCall) -> ToolCall {
        coerce_tool_call(call, &self.types)
    }

    pub(super) fn finish(
        &self,
        message: &ChatMessage,
        reason: FinishReason,
        multiple: bool,
    ) -> (FinishReason, Vec<StreamToolCall>) {
        if !matches!(reason, FinishReason::Stop | FinishReason::ToolCalls) {
            return (reason, Vec::new());
        }
        let calls = message.tool_calls();
        if message
            .content
            .iter()
            .any(|b| matches!(b, ChatContentBlock::ToolCallCandidate { .. }))
            || (reason == FinishReason::ToolCalls && calls.is_empty())
            || (!multiple && calls.len() > 1)
        {
            return (FinishReason::MalformedCall, Vec::new());
        }
        if calls.is_empty() {
            return (reason, Vec::new());
        }
        let mut ids = CallIds::new();
        let mut complete = Vec::with_capacity(calls.len());
        for call in calls {
            if !self.declarations.iter().any(|tool| tool.name == call.name) {
                return (FinishReason::UnexpectedCall, Vec::new());
            }
            let call = self.typed_call(&call);
            let id = ids.call(call.identifier.as_deref().unwrap_or_default(), &call.name);
            let parsed = AiToolCall::read(id, call.name, &call.arguments.json, Some(reason), false);
            if parsed.partial || parsed.arguments.contains_key(UNPARSED_ARGUMENTS_KEY) {
                return (FinishReason::MalformedCall, Vec::new());
            }
            complete.push(parsed.into());
        }
        (FinishReason::ToolCalls, complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uzu::types::basic::ToolCall;

    #[test]
    fn calls_are_typed_and_distinct_and_only_complete_batches_are_delivered() {
        let mut lookup = AiTool::new("lookup", "Look up a seat").unwrap();
        lookup.parameters =
            json!({"properties":{"seat":{"type":"integer"},"code":{"type":"string"}}});
        let definitions = [lookup];
        let mut messages = vec![ChatMessage::system(), ChatMessage::user()];
        let tools = Tools::declare(&definitions, &mut messages);
        assert_eq!(messages[1].role, ChatRole::Developer {});
        let call = ToolCall {
            identifier: Some("duplicate".into()),
            name: "lookup".into(),
            arguments: json!({"seat":"7","code":"003"}).into(),
        };
        let batch = ChatMessage::assistant()
            .with_tool_call(call.clone())
            .with_tool_call(call.clone());
        let (finish, calls) = tools.finish(&batch, FinishReason::ToolCalls, true);
        assert_eq!(finish, FinishReason::ToolCalls);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id, "duplicate");
        assert_ne!(calls[0].id, calls[1].id);
        assert_eq!(calls[0].arguments["seat"], 7);
        assert_eq!(calls[0].arguments["code"], "003");
        assert_eq!(
            tools.finish(&batch, FinishReason::ToolCalls, false),
            (FinishReason::MalformedCall, vec![])
        );
        assert_eq!(
            tools.finish(&batch, FinishReason::Length, true),
            (FinishReason::Length, vec![])
        );
        let pending = batch.with_tool_call_candidate(json!("incomplete").into());
        assert_eq!(
            tools.finish(&pending, FinishReason::ToolCalls, true),
            (FinishReason::MalformedCall, vec![])
        );
        let unknown = batch.with_tool_call(ToolCall {
            name: "other".into(),
            ..call
        });
        assert_eq!(
            tools.finish(&unknown, FinishReason::ToolCalls, true),
            (FinishReason::UnexpectedCall, vec![])
        );
    }
}
