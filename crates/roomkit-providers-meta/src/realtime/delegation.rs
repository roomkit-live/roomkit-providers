//! Hosted reasoning emits all calls for a step, then its response.done.
//! Freeze the batch at that boundary before invoking any tool. This also
//! lets a synchronous handler answer immediately without resuming early.
use super::Result;
use roomkit_providers_client::realtime::{Event, function_arguments};
use serde_json::Value;
use std::collections::HashMap;

struct Call {
    id: String,
    pending: Option<Event>,
    result: Option<String>,
}

#[derive(Default)]
pub(super) struct Steps(HashMap<String, Vec<Call>>);

impl Steps {
    pub(super) fn collect(&mut self, msg: &Value) -> Result<()> {
        let delegation = required(msg, "delegation_id")?;
        let id = required(msg, "call_id")?;
        let name = required(msg, "name")?;
        if self.0.values().flatten().any(|c| c.id == id) {
            return Err("duplicate Muse tool call id".into());
        }
        let calls = self.0.entry(delegation.into()).or_default();
        if calls.first().is_some_and(|c| c.pending.is_none()) {
            return Err("new Muse step before prior tools finished".into());
        }
        calls.push(Call {
            id: id.into(),
            pending: Some(Event::Tool(id.into(), name.into(), function_arguments(msg))),
            result: None,
        });
        Ok(())
    }

    pub(super) fn finish(&mut self, msg: &Value, out: &mut Vec<Event>) -> Result<()> {
        let id = required(msg, "delegation_id")?;
        match required(msg, "status")? {
            "completed" => {
                if let Some(calls) = self.0.get_mut(id) {
                    out.extend(calls.iter_mut().filter_map(|c| c.pending.take()));
                }
            }
            status => {
                if let Some(calls) = self.0.remove(id) {
                    cancel(calls, out);
                }
                if !matches!(status, "superseded" | "cancelled") {
                    out.push(Event::Error(
                        "delegation_failed".into(),
                        "Muse reasoning failed".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    // Return all outputs in call order exactly once, even when tools finish in reverse.
    pub(super) fn answer(&mut self, id: &str, result: String) -> Vec<(String, String)> {
        let Some((key, calls)) = self
            .0
            .iter_mut()
            .find(|(_, calls)| calls.iter().any(|c| c.id == id))
        else {
            return Vec::new();
        };
        let Some(call) = calls
            .iter_mut()
            .find(|c| c.id == id && c.pending.is_none() && c.result.is_none())
        else {
            return Vec::new();
        };
        call.result = Some(result);
        if calls.iter().any(|c| c.result.is_none()) {
            return Vec::new();
        }
        let key = key.clone();
        self.0
            .remove(&key)
            .into_iter()
            .flatten()
            .filter_map(|c| Some((c.id, c.result?)))
            .collect()
    }

    pub(super) fn cut(&mut self, out: &mut Vec<Event>) {
        for (_, calls) in self.0.drain() {
            cancel(calls, out);
        }
    }
}

fn cancel(calls: Vec<Call>, out: &mut Vec<Event>) {
    let ids: Vec<_> = calls
        .into_iter()
        .filter(|c| c.pending.is_none() && c.result.is_none())
        .map(|c| c.id)
        .collect();
    if !ids.is_empty() {
        out.push(Event::Cancelled(ids));
    }
}

pub(super) fn required<'a>(msg: &'a Value, name: &str) -> Result<&'a str> {
    msg.get(name)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("missing Muse event field {name}").into())
}
