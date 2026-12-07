//! Qwen4 can read an additional system message at a continuation boundary. Only
//! the capability span certified by the channel moves there. The rest of the
//! system message and every real transcript message still match exactly.
use std::{collections::BTreeMap, fmt::Write};

use roomkit_ai::{AiContext, AiRole};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uzu::types::basic::ToolNamespace;
use uzu::types::session::chat::{ChatContentBlock, ChatMessage, ChatRole};

use super::{history, tools::Tools};

const RULES: &str = "Current capability instructions (replace previous capability instructions):";
const FUNCTIONS: &str = "Current callable functions (this complete list replaces all earlier declarations). Use their exact names and parameters with the native tool-call syntax:";

pub(super) struct Capabilities {
    channel: String,
    rules: String,
    functions: ToolNamespace,
    hashes: [String; 2],
}

fn hash(bytes: &[u8]) -> String {
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(&mut digest, "{byte:02x}");
    }
    digest
}

impl Capabilities {
    pub(super) fn prepare(ctx: &AiContext, messages: &mut Vec<ChatMessage>) -> Option<Self> {
        let layout = ctx.metadata.get("capability_prompt")?;
        let channel = layout.get("channel")?.as_str()?.to_owned();
        if channel.is_empty()
            || (ctx.system_prompt.is_none()
                && ctx
                    .messages
                    .first()
                    .is_some_and(|m| m.role == AiRole::System))
        {
            return None;
        }
        let prompt = ctx.system_prompt.as_deref().unwrap_or_default();
        let start = usize::try_from(layout.get("start")?.as_u64()?).ok()?;
        let end = usize::try_from(layout.get("end")?.as_u64()?).ok()?;
        let rules = prompt.get(start..end)?.to_owned();
        if layout.get("sha256")?.as_str()? != hash(prompt.as_bytes()) || ctx.tools.is_empty() {
            return None;
        }
        let mut definitions = Tools::functions(&ctx.tools);
        definitions.sort_by(|a, b| a.name.cmp(&b.name));
        let functions = Tools::namespace(definitions);
        let hashes = [
            hash(rules.as_bytes()),
            hash(&serde_json::to_vec(&functions).ok()?),
        ];
        // The immutable instructions straddle the capability section. Keep their
        // boundary explicit, even when one side is empty.
        let fixed = format!(
            "{}\n\nFollow the current capability instructions and callable function catalogue supplied in system messages.{}",
            prompt.get(..start)?,
            prompt.get(end..)?
        );
        if ctx.system_prompt.is_some() {
            let first = messages.first_mut()?;
            let Some(ChatContentBlock::Text { value }) = first.content.first_mut() else {
                return None;
            };
            if first.role != (ChatRole::System {}) || value != prompt {
                return None;
            }
            *value = fixed;
        } else if let Some(first) = messages
            .first_mut()
            .filter(|m| m.role == ChatRole::System {})
        {
            *first = first.with_text(fixed);
        } else {
            messages.insert(0, ChatMessage::system().with_text(fixed));
        }
        Some(Self {
            channel,
            rules,
            functions,
            hashes,
        })
    }

    fn update(&self, previous: Option<&[String; 2]>) -> Option<ChatMessage> {
        let mut sections = Vec::new();
        if previous.is_none_or(|p| p[0] != self.hashes[0]) {
            sections.push(format!("{RULES}\n{}", self.rules.trim_start()));
        }
        let changed_tools = previous.is_none_or(|p| p[1] != self.hashes[1]);
        if changed_tools {
            sections.push(FUNCTIONS.to_owned());
        }
        if sections.is_empty() {
            return None;
        }
        let message = ChatMessage::system().with_text(sections.join("\n\n"));
        Some(if changed_tools {
            message.with_tool_namespaces(vec![self.functions.clone()])
        } else {
            message
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Replay {
    // Physical positions of the adapter's own system messages. No text marker
    // from an author, tool or checkpoint transcript confers that provenance.
    updates: Vec<usize>,
    current: Option<[String; 2]>,
    channel: Option<String>,
    pub(super) tool_replies: Vec<usize>, // logical positions, excluding updates
}

impl Replay {
    pub(super) fn cold(input: &mut Vec<ChatMessage>, current: Option<&Capabilities>) -> Self {
        let mut replay = Self::default();
        if let Some(current) = current {
            // The static system message precedes the initial declaration.
            replay.channel = Some(current.channel.clone());
            replay.append(input, 1, 0, current);
        }
        replay
    }

    fn append(
        &mut self,
        input: &mut Vec<ChatMessage>,
        at: usize,
        offset: usize,
        current: &Capabilities,
    ) {
        if let Some(update) = current.update(self.current.as_ref()) {
            input.insert(at, update);
            self.updates.push(offset + at);
            self.current = Some(current.hashes.clone());
        }
    }

    pub(super) fn extend(
        &mut self,
        input: &mut Vec<ChatMessage>,
        mut stored: Vec<ChatMessage>,
        tools: &Tools,
        current: Option<&Capabilities>,
    ) -> Result<(), Value> {
        let physical = stored.len();
        if self.channel.as_deref() != current.map(|c| c.channel.as_str())
            || self.current.is_some() != current.is_some()
            || self.updates.is_empty() != self.current.is_none()
            || !self.updates.is_sorted_by(|a, b| a < b)
            || self
                .updates
                .iter()
                .any(|&i| stored.get(i).is_none_or(|m| m.role != ChatRole::System {}))
        {
            return Err(json!({"reason":"capability_layout"}));
        }
        // A historical assistant call was coerced with its own parameters.
        // Rechecking it with today's schema can both reject a valid old integer
        // and accept an edit to its type after a tool was removed or replaced.
        let mut declarations = BTreeMap::new();
        for (skipped, &position) in self.updates.iter().enumerate() {
            let update = stored
                .get(position)
                .ok_or_else(|| json!({"reason":"capability_layout"}))?;
            if let Some(namespace) = update.tool_namespaces().first() {
                declarations.insert(position - skipped, Tools::from_namespace(namespace));
            }
        }
        let mut index = 0;
        stored.retain(|_| {
            let keep = self.updates.binary_search(&index).is_err();
            index += 1;
            keep
        });
        history::check_extension(input, &stored, &self.tool_replies, |i| {
            if current.is_some() {
                declarations.range(..=i).next_back().map(|(_, tools)| tools)
            } else {
                Some(tools)
            }
        })?;
        input.drain(..stored.len());
        if let Some(current) = current {
            self.append(input, 0, physical, current);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
