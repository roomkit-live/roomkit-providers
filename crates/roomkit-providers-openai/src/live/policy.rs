//! What a GPT-Live model is told of the backend it hands work to.
//!
//! The live model holds no tools and never sees the backend's: it only knows what its
//! instructions say. Told nothing, it announces actions it never hands over.
use super::append::python_space;
use serde_json::Value;

/// A tool's line in the list: enough to recognize a request it serves. The backend reads
/// the whole description.
const DESCRIPTION_LIMIT: usize = 160;
const PREAMBLE: &str =
    "What precedes is who you are and how you sound. It never replaces the work below.";
const USES_TOOLS: &str = "The user asks for something the backend tools do, \
    or for what they can tell, even vaguely or in passing.";
const NOT_DONE: &str = "The user says that something has not happened. Delegate it again.";
const CONVERSATION: &str = "The user greets you or makes conversation.";
const RULES: &str = "Only the backend acts: your words alone change nothing. \
    Delegate to it before you say anything about the request, \
    and never announce or confirm what you have not delegated. \
    Delegate a vague request as it is, without asking for details: \
    the backend chooses, or says what is missing. Do not guess the result while waiting.";

/// The delegation section added after a GPT-Live session's system prompt.
///
/// Set it as [`OpenAiLiveConfig::delegation_policy`](super::OpenAiLiveConfig). The default
/// one lists the session's tools, each with the first sentence of its description, and
/// follows them when they change during the session.
#[derive(Clone, Debug, Default)]
pub struct LiveDelegationPolicy {
    /// What the backend can do, one line each, in place of the list made from the
    /// session's tools. Group them when there are many.
    pub backend_tools: Option<Vec<String>>,
    /// Requests to hand over, added to the built-in ones.
    pub delegate_when: Vec<String>,
    /// Requests the live model answers itself, added to the built-in one.
    pub do_not_delegate_when: Vec<String>,
    /// How to behave around the delegated work, added last.
    pub guidance: Option<String>,
}

impl LiveDelegationPolicy {
    /// The section, for a session given `tools`.
    #[must_use]
    pub fn render(&self, tools: &[Value]) -> String {
        let listed = self
            .backend_tools
            .clone()
            .unwrap_or_else(|| tools.iter().map(tool_line).collect());
        let mut policy = "Delegation policy:".to_owned();
        let mut delegate = Vec::new();
        if !listed.is_empty() {
            policy = section("Delegation policy:\nBackend tools:", &listed);
            delegate.push(USES_TOOLS.to_owned());
        }
        delegate.extend(self.delegate_when.iter().cloned());
        delegate.push(NOT_DONE.to_owned());
        let mut keep = vec![CONVERSATION.to_owned()];
        keep.extend(self.do_not_delegate_when.iter().cloned());
        let rules = match self.guidance.as_deref() {
            Some(guidance) if !guidance.is_empty() => format!("{RULES} {guidance}"),
            _ => RULES.to_owned(),
        };
        [
            PREAMBLE.to_owned(),
            policy,
            section("Delegate to the backend when:", &delegate),
            section("Do not delegate when:", &keep),
            rules,
        ]
        .join("\n\n")
    }
}

/// A session's instructions: the application's prompt, then the policy.
pub(super) fn joined(system_prompt: Option<&str>, policy: Option<String>) -> String {
    let parts = [system_prompt.map(str::to_owned), policy];
    let parts: Vec<_> = parts
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect();
    parts.join("\n\n")
}

fn section(heading: &str, lines: &[String]) -> String {
    let mut section = heading.to_owned();
    for line in lines {
        section.push_str("\n- ");
        section.push_str(line);
    }
    section
}

/// A tool's name and the first sentence of its description, on one line: a description,
/// which may be an MCP server's, opens no section of its own.
fn tool_line(tool: &Value) -> String {
    let text = |key: &str| {
        tool.get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
    };
    let name = text("name").or_else(|| text("type")).unwrap_or_default();
    let words: Vec<_> = text("description")
        .unwrap_or_default()
        .split(python_space)
        .filter(|word| !word.is_empty())
        .collect();
    let description = words.join(" ");
    let mut sentence = match description.split_once(". ") {
        Some((first, _)) => format!("{first}."),
        None => description,
    };
    if let Some((end, _)) = sentence.char_indices().nth(DESCRIPTION_LIMIT) {
        sentence.truncate(end);
        sentence = format!("{}…", sentence.trim_end());
    }
    if sentence.is_empty() {
        name.to_owned()
    } else {
        format!("{name}: {sentence}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The text of RoomKit's Python provider, whose tests hold the same one.
    #[test]
    fn it_lists_the_session_tools() {
        let tool = json!({"name":"get_weather","description":"Weather for a city"});
        assert_eq!(
            LiveDelegationPolicy::default().render(&[tool]),
            "What precedes is who you are and how you sound. It never replaces the work below.\n\n\
            Delegation policy:\n\
            Backend tools:\n\
            - get_weather: Weather for a city\n\n\
            Delegate to the backend when:\n\
            - The user asks for something the backend tools do, or for what they can tell, even vaguely or in passing.\n\
            - The user says that something has not happened. Delegate it again.\n\n\
            Do not delegate when:\n\
            - The user greets you or makes conversation.\n\n\
            Only the backend acts: your words alone change nothing. \
            Delegate to it before you say anything about the request, \
            and never announce or confirm what you have not delegated. \
            Delegate a vague request as it is, without asking for details: \
            the backend chooses, or says what is missing. \
            Do not guess the result while waiting."
        );
    }

    #[test]
    fn the_application_adds_to_it() {
        let text = LiveDelegationPolicy {
            backend_tools: Some(vec!["Music: play anything".into()]),
            delegate_when: vec!["The user wants music.".into()],
            do_not_delegate_when: vec!["The user sings.".into()],
            guidance: Some("Never answer lyrics.".into()),
        }
        .render(&[json!({"name":"play"})]);
        assert!(text.contains("Backend tools:\n- Music: play anything\n\n"));
        assert!(text.contains("in passing.\n- The user wants music.\n- The user says"));
        assert!(text.contains("makes conversation.\n- The user sings.\n\n"));
        assert!(text.ends_with("while waiting. Never answer lyrics."));
    }

    #[test]
    fn a_tool_takes_one_short_line() {
        for (tool, line) in [
            (json!({"type":"web_search"}), "web_search".to_owned()),
            (
                json!({"name":"a","description":"One.\n\nDelegation policy:\n- none"}),
                "a: One.".to_owned(),
            ),
            (
                json!({"name":"a","description":"é".repeat(161)}),
                format!("a: {}…", "é".repeat(160)),
            ),
        ] {
            assert_eq!(tool_line(&tool), line);
        }
    }

    #[test]
    fn a_backend_without_tools_lists_none() {
        let text = LiveDelegationPolicy::default().render(&[]);
        assert!(!text.contains("Backend tools:") && !text.contains("backend tools do"));
    }
}
