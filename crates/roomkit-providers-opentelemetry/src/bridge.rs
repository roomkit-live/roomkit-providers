//! Shared by the native SDK adapter and the Python extension. Spans and
//! contexts belong to the application's OpenTelemetry SDK in each runtime.

use std::collections::{BTreeMap, HashMap, VecDeque};

pub const ENDED_SPANS_KEPT: usize = 10_000;

#[derive(Debug)]
pub struct Spans<S, C> {
    pub active: HashMap<String, S>,
    ended: HashMap<String, C>,
    order: VecDeque<String>,
}

impl<S, C> Default for Spans<S, C> {
    fn default() -> Self {
        Self {
            active: HashMap::new(),
            ended: HashMap::new(),
            order: VecDeque::new(),
        }
    }
}

impl<S, C> Spans<S, C> {
    pub fn parent(&self, id: &str, context: impl FnOnce(&S) -> &C) -> Option<&C> {
        self.active
            .get(id)
            .map(context)
            .or_else(|| self.ended.get(id))
    }

    pub fn ended(&self) -> &HashMap<String, C> {
        &self.ended
    }

    /// Retain just a non-recording context for a late child.
    pub fn finish(&mut self, id: &str, context: impl FnOnce(&S) -> C) -> Option<S> {
        let (id, span) = self.active.remove_entry(id)?;
        if self.ended.insert(id.clone(), context(&span)).is_none() {
            self.order.push_back(id);
        }
        if self.order.len() > ENDED_SPANS_KEPT
            && let Some(oldest) = self.order.pop_front()
        {
            self.ended.remove(&oldest);
        }
        Some(span)
    }
}

/// Attributes supplied explicitly by the caller are applied last by each SDK.
pub fn tags(
    kind: &str,
    metadata: &BTreeMap<String, String>,
    room: Option<&str>,
    session: Option<&str>,
    channel: Option<&str>,
) -> HashMap<String, String> {
    let mut tags = HashMap::from([("roomkit.span_kind".to_owned(), kind.to_owned())]);
    for (key, value) in metadata {
        tags.insert(format!("roomkit.{key}"), value.clone());
    }
    for (key, value) in [
        ("room_id", room),
        ("session_id", session),
        ("channel_id", channel),
    ] {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            tags.insert(format!("roomkit.{key}"), value.to_owned());
        }
    }
    tags
}

#[derive(Debug)]
pub struct Metric {
    pub histogram: bool,
    pub unit: String,
    pub description: String,
}

impl Metric {
    pub fn new(name: &str, unit: String) -> Self {
        let histogram = name.contains("duration") || name.contains("ttfb");
        Self {
            histogram,
            unit: if histogram && unit.is_empty() {
                "ms".to_owned()
            } else {
                unit
            },
            description: format!("RoomKit metric: {name}"),
        }
    }
}
