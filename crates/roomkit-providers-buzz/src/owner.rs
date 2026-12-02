//! The owner's control commands: buzzkit's `parse_owner_command` and the
//! gate Python's source holds them to.

use serde_json::Value;

use crate::json::{is_kind, member, python_strip, truthy};
use crate::readers::KIND_STREAM_MESSAGE;

/// The commands an owner gives: buzzkit's `OWNER_COMMANDS`.
const OWNER_COMMANDS: [&str; 3] = ["shutdown", "cancel", "rotate"];

/// The command `event` gives the agent `agent_pubkey`: buzzkit's
/// `parse_owner_command`. A chat message whose content, its blanks at its
/// ends left out, is `!` and one of the commands, and which mentions the
/// agent in a `p` tag. Who wrote it is the caller's to check.
pub(crate) fn owner_command(event: &Value, agent_pubkey: &str) -> Option<&'static str> {
    if !is_kind(event, KIND_STREAM_MESSAGE) {
        return None;
    }
    let content = member(event, "content").filter(|content| truthy(content));
    let content = content.map(roomkit_providers_client::delivery::python_str);
    let content = content.unwrap_or_default();
    let named = python_strip(&content).strip_prefix('!')?;
    let command = OWNER_COMMANDS
        .into_iter()
        .find(|command| *command == named)?;
    let Some(Value::Array(tags)) = member(event, "tags") else {
        return None;
    };
    let mentioned = tags.iter().filter_map(Value::as_array).any(|tag| {
        tag.first().is_some_and(|name| name == "p")
            && tag
                .get(1)
                .is_some_and(|mentioned| mentioned == agent_pubkey)
    });
    mentioned.then_some(command)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::owner_command;

    #[test]
    fn a_command_mentions_the_agent() {
        let event = |content: &str, tags| json!({"kind": 9, "content": content, "tags": tags});
        let to_agent = json!([["p", "agent"]]);
        assert_eq!(
            owner_command(&event(" !rotate\n", to_agent.clone()), "agent"),
            Some("rotate")
        );
        assert_eq!(
            owner_command(&event("!shutdown now", to_agent.clone()), "agent"),
            None
        );
        assert_eq!(
            owner_command(&event("!shutdown", json!([["p", "other"]])), "agent"),
            None
        );
        assert_eq!(owner_command(&event("!stop", to_agent), "agent"), None);
    }
}
