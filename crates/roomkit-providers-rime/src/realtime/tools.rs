//! Resume a tool round once, after both the last receipt and the response boundary.
use roomkit_providers_client::realtime::{Event, function_arguments};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Tools(Vec<Round>);
#[derive(Default)]
struct Round {
    id: String,
    finished: bool,
    calls: BTreeMap<String, Status>,
}
#[derive(PartialEq, Eq)]
enum Status {
    Open,
    Sent,
    Received,
}
impl Tools {
    pub(super) fn call(&mut self, event: &Value) -> Option<Event> {
        let id = event["call_id"].as_str().filter(|s| !s.is_empty())?;
        let Some(parent) = event["response_id"].as_str().filter(|s| !s.is_empty()) else {
            return Some(Event::Error(
                "invalid_tool_call".into(),
                "Missing Prism response ID".into(),
            ));
        };
        if self.0.iter().any(|r| r.calls.contains_key(id)) {
            return None;
        }
        let index = self
            .0
            .iter()
            .position(|r| r.id == parent)
            .unwrap_or_else(|| {
                self.0.push(Round {
                    id: parent.to_owned(),
                    ..Round::default()
                });
                self.0.len() - 1
            });
        self.0.get_mut(index)?.calls.insert(id.into(), Status::Open);
        Some(Event::Tool(
            id.into(),
            event["name"].as_str().unwrap_or_default().into(),
            function_arguments(event),
        ))
    }
    pub(super) fn submit(&mut self, id: &str) -> Option<String> {
        for r in &mut self.0 {
            if let Some(status) = r.calls.get_mut(id)
                && *status == Status::Open
            {
                *status = Status::Sent;
                return Some(r.id.clone());
            }
        }
        None
    }
    pub(super) fn receipt(&mut self, id: &str) {
        for r in &mut self.0 {
            if let Some(status) = r.calls.get_mut(id)
                && *status == Status::Sent
            {
                *status = Status::Received;
            }
        }
    }
    pub(super) fn done(&mut self, parent: &str) {
        if let Some(r) = self.0.iter_mut().find(|r| r.id == parent) {
            r.finished = true;
        }
    }
    pub(super) fn next(&mut self) -> Option<String> {
        let i = self
            .0
            .iter()
            .position(|r| r.finished && r.calls.values().all(|s| *s == Status::Received))?;
        Some(self.0.remove(i).id)
    }
    pub(super) fn cancel(&mut self, parent: &str) -> Option<Event> {
        let i = self.0.iter().position(|r| r.id == parent)?;
        let ids: Vec<_> = self
            .0
            .remove(i)
            .calls
            .into_iter()
            .filter_map(|(id, state)| (state == Status::Open).then_some(id))
            .collect();
        (!ids.is_empty()).then_some(Event::Cancelled(ids))
    }
    pub(super) fn clear(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        while let Some(id) = self.0.first().map(|r| r.id.clone()) {
            events.extend(self.cancel(&id));
        }
        events
    }
}
