//! The agent reports changes even between turns. Keep only its display data.

use roomkit::{
    ConversationStore, RoomKit, RoomKitError, SubscribeRoomOptions,
    model::RoomId,
    realtime::{EphemeralEvent, EphemeralEventType},
};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Agent {
    recent: std::collections::VecDeque<Report>,
}

#[derive(Default)]
struct Report {
    channel: String,
    session: String,
    model: String,
    usage: String,
}

impl Agent {
    fn update(&mut self, event: &EphemeralEvent) {
        if event.r#type != EphemeralEventType::Custom {
            return;
        }
        let data = &event.data;
        let Some(channel) = event
            .channel_id
            .as_ref()
            .map(roomkit::model::ChannelId::as_str)
            .or_else(|| data.get("channel_id")?.as_str())
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        let (model, usage) = match data.get("type").and_then(serde_json::Value::as_str) {
            Some("acp_config_options") => {
                let Some(model) = ["labels", "values"].into_iter().find_map(|k| {
                    data.get(k)?
                        .get("model")?
                        .as_str()
                        .filter(|s| !s.is_empty())
                }) else {
                    return;
                };
                (Some(model), None)
            }
            Some("acp_usage") => {
                let Some(info) = data.get("usage") else {
                    return;
                };
                let (Some(used), Some(size)) = (
                    info.get("used").and_then(serde_json::Value::as_u64),
                    info.get("size").and_then(serde_json::Value::as_u64),
                ) else {
                    return;
                };
                (None, Some(format!("{used}/{size}")))
            }
            _ => return,
        };
        let session = data
            .get("session_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if channel.len() > 512 || session.len() > 512 {
            return;
        }
        let mut report = self
            .recent
            .iter()
            .position(|r| r.channel == channel && r.session == session)
            .and_then(|index| self.recent.remove(index))
            .unwrap_or_else(|| Report {
                channel: channel.to_owned(),
                session: session.to_owned(),
                ..Report::default()
            });
        if let Some(model) = model {
            report.model = model.chars().take(128).collect();
        }
        if let Some(usage) = usage {
            report.usage = usage;
        }
        self.recent.push_front(report);
        self.recent.truncate(32);
    }

    pub(crate) fn label(&self) -> String {
        self.recent
            .front()
            .map(|r| format!("{} {}", r.model, r.usage).trim().to_owned())
            .unwrap_or_default()
    }
}

pub(crate) struct Subscription<S: ConversationStore> {
    kit: RoomKit<S>,
    id: Option<String>,
}

impl<S: ConversationStore> Subscription<S> {
    pub(crate) async fn attach(
        kit: &RoomKit<S>,
        room: &RoomId,
        state: Arc<Mutex<Agent>>,
    ) -> Result<Self, RoomKitError> {
        let id = kit
            .subscribe_room(
                room,
                move |event| {
                    state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .update(&event);
                    async {}
                },
                SubscribeRoomOptions::default(),
            )
            .await?;
        Ok(Self {
            kit: kit.clone(),
            id: Some(id),
        })
    }

    pub(crate) async fn finish(mut self) {
        if let Some(id) = &self.id {
            self.kit.unsubscribe_room(id).await;
        }
        self.id = None;
    }
}

impl<S: ConversationStore> Drop for Subscription<S> {
    fn drop(&mut self) {
        if let Some(id) = self.id.take()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            let kit = self.kit.clone();
            handle.spawn(async move {
                kit.unsubscribe_room(&id).await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit::{RoomKitOptions, model::ChannelId, realtime::InMemoryRealtime};
    use serde_json::json;
    #[tokio::test]
    async fn model_and_usage_follow_the_agent_even_between_turns()
    -> Result<(), roomkit::ChannelError> {
        let backend = Arc::new(InMemoryRealtime::default());
        let kit = RoomKit::new(RoomKitOptions {
            realtime: Some(Arc::<InMemoryRealtime>::clone(&backend)),
            ..RoomKitOptions::default()
        });
        let state = Arc::new(Mutex::new(Agent::default()));
        let room = kit
            .create_room(roomkit::CreateRoomOptions::default())
            .await?
            .id;
        let sub = Subscription::attach(&kit, &room, Arc::clone(&state)).await?;
        assert_eq!(backend.subscription_count(), 1);
        let mut event = EphemeralEvent::new(room.clone(), EphemeralEventType::Custom, "agent");
        event.channel_id = Some(ChannelId::new("agent")?);
        event
            .data
            .insert("type".into(), json!("acp_config_options"));
        event
            .data
            .insert("labels".into(), json!({"model":"Example"}));
        kit.realtime().publish_to_room(&room, event).await?;
        let mut event = EphemeralEvent::new(room.clone(), EphemeralEventType::Custom, "agent");
        event.channel_id = Some(ChannelId::new("agent")?);
        event.data.insert("type".into(), json!("acp_usage"));
        event
            .data
            .insert("usage".into(), json!({"used":31,"size":4000}));
        kit.realtime().publish_to_room(&room, event).await?;
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while state.lock().unwrap().label() != "Example 31/4000" {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert_eq!(state.lock().unwrap().label(), "Example 31/4000");
        sub.finish().await;
        assert_eq!(backend.subscription_count(), 0);
        Ok(())
    }

    #[test]
    fn reports_do_not_mix_acp_sessions_or_channels() {
        let mut tracker = Agent::default();
        let mut event = EphemeralEvent::new(
            RoomId::new("room").unwrap(),
            EphemeralEventType::Custom,
            "agent",
        );
        event.channel_id = Some(ChannelId::new("a").unwrap());
        event.data.insert("session_id".into(), json!("first"));
        event
            .data
            .insert("type".into(), json!("acp_config_options"));
        event.data.insert("labels".into(), json!({"model":"One"}));
        tracker.update(&event);
        event.channel_id = Some(ChannelId::new("b").unwrap());
        event.data.insert("labels".into(), json!({"model":"Two"}));
        tracker.update(&event);
        event.channel_id = Some(ChannelId::new("a").unwrap());
        event.data.insert("type".into(), json!("acp_usage"));
        event
            .data
            .insert("usage".into(), json!({"used":2,"size":20}));
        tracker.update(&event);
        assert_eq!(tracker.label(), "One 2/20");
        event.data.insert("session_id".into(), json!("next"));
        tracker.update(&event);
        assert_eq!(tracker.label(), "2/20");
    }
}
