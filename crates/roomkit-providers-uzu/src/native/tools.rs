//! Uzu describes functions in a developer message. RoomKit owns their execution.

use roomkit_ai::{
    AiTool, AiToolCall, CallIds, FinishReason, StreamToolCall, declared_parameters,
    some_vendor_accepts_tool_name,
};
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

pub(super) struct Tools {
    enabled: bool,
    types: ToolParameterTypes,
}

impl Tools {
    #[cfg(test)]
    pub(super) fn declare(tools: &[AiTool], messages: &mut Vec<ChatMessage>) -> Self {
        Self::for_request(tools, messages, false)
    }

    pub(super) fn for_request(
        tools: &[AiTool],
        messages: &mut Vec<ChatMessage>,
        updates: bool,
    ) -> Self {
        let functions = Self::functions(tools);
        let catalog = Self::from_functions(functions.iter());
        if !updates && !functions.is_empty() {
            let namespace = Self::namespace(functions);
            let position = messages
                .iter()
                .take_while(|m| m.role == (ChatRole::System {}))
                .count();
            messages.insert(
                position,
                ChatMessage::developer().with_tool_namespaces(vec![namespace]),
            );
        }
        catalog
    }

    fn from_functions<'a>(functions: impl Iterator<Item = &'a ToolFunction>) -> Self {
        let mut functions = functions.peekable();
        let enabled = functions.peek().is_some();
        let types = ToolParameterTypes::from_parameters(
            functions.filter_map(|f| f.parameters.as_ref().map(|p| (f.name.as_str(), p))),
        );
        Self { enabled, types }
    }

    pub(super) fn from_namespace(namespace: &ToolNamespace) -> Self {
        Self::from_functions(namespace.tools.iter().map(|description| match description {
            ToolDescription::Function { tool_function } => tool_function,
        }))
    }

    pub(super) fn functions(tools: &[AiTool]) -> Vec<ToolFunction> {
        tools
            .iter()
            .map(|tool| ToolFunction {
                name: tool.name.clone(),
                description: tool.description.clone(),
                parameters: Some(declared_parameters(Some(&tool.parameters)).into()),
                return_definition: None,
            })
            .collect()
    }

    pub(super) fn namespace(functions: Vec<ToolFunction>) -> ToolNamespace {
        ToolNamespace {
            name: "functions".into(),
            description: None,
            tools: functions
                .into_iter()
                .map(|tool_function| ToolDescription::Function { tool_function })
                .collect(),
        }
    }

    // Some encodings first stream a bare JSON object as text, then replace
    // it with a call. Emit that prefix only once its final role is known.
    pub(super) fn hold_text(&self, text: &str) -> bool {
        let trimmed = text.trim_start();
        self.enabled && (trimmed.is_empty() || trimmed.starts_with('{'))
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
        if !self.enabled {
            return (FinishReason::UnexpectedCall, Vec::new());
        }
        let mut ids = CallIds::new();
        let mut complete = Vec::with_capacity(calls.len());
        for call in calls {
            // Tool search can omit a configured schema from this request. RoomKit
            // resolves each complete call against the turn catalogue and its policy.
            if !some_vendor_accepts_tool_name(&call.name) {
                return (FinishReason::MalformedCall, Vec::new());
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
        let invalid = ChatMessage::assistant().with_tool_call(ToolCall {
            name: " ".into(),
            ..call
        });
        assert_eq!(
            tools.finish(&invalid, FinishReason::ToolCalls, true),
            (FinishReason::MalformedCall, vec![])
        );
    }

    #[test]
    fn a_deferred_mcp_call_and_discovery_reach_the_host_in_order() {
        let definitions = [AiTool::new("find_tools", "Search the catalogue").unwrap()];
        let tools = Tools::declare(&definitions, &mut Vec::new());
        let batch = ChatMessage::assistant()
            .with_tool_call(ToolCall {
                identifier: None,
                name: "mcp__dnd-1__list_campaigns".into(),
                arguments: json!({}).into(),
            })
            .with_tool_call(ToolCall {
                identifier: None,
                name: "find_tools".into(),
                arguments: json!({"query": "campaign"}).into(),
            });
        let (reason, calls) = tools.finish(&batch, FinishReason::Stop, true);
        assert_eq!(reason, FinishReason::ToolCalls);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].name, "mcp__dnd-1__list_campaigns");
        assert_eq!(calls[1].name, "find_tools");
        assert_eq!(calls[1].arguments["query"], "campaign");
        let disabled = Tools::declare(&[], &mut Vec::new());
        assert_eq!(
            disabled.finish(&batch, FinishReason::ToolCalls, true),
            (FinishReason::UnexpectedCall, vec![])
        );
    }
}
