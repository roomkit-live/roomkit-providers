//! The backend may finish before, during, or after submission of its tool outputs.
use roomkit_realtime::RealtimeToolArguments;
use serde_json::Value;
use std::collections::{HashMap, hash_map::Entry};

#[derive(Default)]
struct Response {
    finished: bool,
    had_calls: bool,
    open: usize,
    sending: usize,
}
#[derive(Default)]
pub(super) struct Calls {
    responses: HashMap<String, Response>,
    owners: HashMap<String, String>,
}
impl Calls {
    pub(super) fn created(&mut self, key: &str) {
        self.responses.entry(key.to_owned()).or_default();
    }
    pub(super) fn book(&mut self, key: &str, id: &str) {
        if id.is_empty() {
            return;
        }
        if let Entry::Vacant(entry) = self.owners.entry(id.to_owned()) {
            entry.insert(key.to_owned());
            let response = self.responses.entry(key.to_owned()).or_default();
            response.open += 1;
            response.had_calls = true;
        }
    }
    pub(super) fn begin_output(&mut self, id: &str) -> Option<String> {
        let key = self.owners.remove(id)?;
        let response = self.responses.get_mut(&key)?;
        response.open -= 1;
        response.sending += 1;
        Some(key)
    }
    pub(super) fn sent(&mut self, key: &str) -> bool {
        if let Some(r) = self.responses.get_mut(key) {
            r.sending -= 1;
        }
        self.take_ready(key)
    }
    pub(super) fn finished(&mut self, key: &str) -> bool {
        if let Some(r) = self.responses.get_mut(key) {
            r.finished = true;
        }
        self.take_ready(key)
    }
    fn take_ready(&mut self, key: &str) -> bool {
        if self
            .responses
            .get(key)
            .is_some_and(|r| r.finished && r.open == 0 && r.sending == 0)
        {
            return self.responses.remove(key).is_some_and(|r| r.had_calls);
        }
        false
    }
    pub(super) fn abandon(&mut self) -> Vec<String> {
        self.responses.clear();
        self.owners.drain().map(|(id, _)| id).collect()
    }
}
pub(super) fn arguments(item: &Value) -> RealtimeToolArguments {
    let raw = &item["arguments"];
    let cut = item["status"] == "incomplete";
    if roomkit_ai::unreadable_arguments(raw) {
        let text = raw.as_str().map_or_else(|| raw.to_string(), str::to_owned);
        return if cut {
            RealtimeToolArguments::Cut(text)
        } else {
            RealtimeToolArguments::Text(text)
        };
    }
    if cut
        && raw
            .as_str()
            .is_none_or(roomkit_core::rules::transcript::is_blank)
    {
        return RealtimeToolArguments::Cut(String::new());
    }
    RealtimeToolArguments::Object(
        raw.as_object()
            .cloned()
            .unwrap_or_else(|| roomkit_ai::tool_arguments(raw.as_str().unwrap_or_default())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reissued_id_during_output_holds_the_completed_response() {
        let mut calls = Calls::default();
        calls.book("d", "a");
        assert!(!calls.finished("d"));
        assert_eq!(calls.begin_output("a").as_deref(), Some("d"));
        calls.book("d", "a");
        assert!(!calls.sent("d"));
        assert_eq!(calls.begin_output("a").as_deref(), Some("d"));
        assert!(calls.sent("d"));
        assert!(!calls.finished("d"));
    }
}

#[cfg(test)]
mod completion_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn independent_responses_resume_only_after_every_send_and_the_terminal_event() {
        let mut calls = Calls::default();
        calls.created("text");
        assert!(!calls.finished("text"));
        calls.book("a", "1");
        calls.book("a", "2");
        calls.book("b", "3");
        calls.book("b", "2");
        assert_eq!(calls.begin_output("1").as_deref(), Some("a"));
        assert!(!calls.sent("a"));
        assert!(!calls.finished("a"));
        assert_eq!(calls.begin_output("2").as_deref(), Some("a"));
        assert!(calls.sent("a"));
        assert_eq!(calls.begin_output("3").as_deref(), Some("b"));
        assert!(!calls.sent("b"));
        assert!(calls.finished("b"));
        assert!(calls.begin_output("unknown").is_none());
        assert_eq!(calls.abandon(), Vec::<String>::new());
    }
    #[test]
    fn only_readable_uncut_arguments_run() {
        for (args, state, expected) in [
            (
                json!("\u{001c}"),
                "incomplete",
                RealtimeToolArguments::Cut(String::new()),
            ),
            (
                json!("not json"),
                "completed",
                RealtimeToolArguments::Text("not json".into()),
            ),
            (
                json!("{"),
                "incomplete",
                RealtimeToolArguments::Cut("{".into()),
            ),
            (
                json!({}),
                "incomplete",
                RealtimeToolArguments::Cut(String::new()),
            ),
            (
                json!("null"),
                "completed",
                RealtimeToolArguments::Object(roomkit::model::Metadata::new()),
            ),
            (
                json!("{}"),
                "incomplete",
                RealtimeToolArguments::Object(roomkit::model::Metadata::new()),
            ),
        ] {
            assert_eq!(
                arguments(&json!({"arguments":args,"status":state})),
                expected
            );
        }
    }
}
