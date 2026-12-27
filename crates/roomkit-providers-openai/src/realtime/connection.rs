use super::{Result, Secrets, Service, events::Turn};
use crate::websocket::dial;
use roomkit::voice::VoiceSession;
use roomkit_providers_client::realtime::{Event, Protocol, Socket, send, update_session};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

pub(super) enum Action {
    Send(Value, bool),
    Cancel,
    Result(String, String, Option<Value>),
    Continue,
}

pub(super) async fn open(
    config: &impl Service,
    update: &Value,
    secrets: &Secrets,
) -> Result<(Socket, Option<String>)> {
    let socket = dial(config.url()?.as_str(), config.key()).await?;
    update_session(
        socket,
        update,
        "connection closed before session.updated",
        |error| {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("session.update rejected");
            secrets.clean(message, 512).into()
        },
    )
    .await
}

impl Protocol for Turn {
    type Action = Action;

    fn receive(&mut self, _session: &VoiceSession, message: Message) -> Result<Vec<Event>> {
        let Message::Text(raw) = message else {
            return Ok(Vec::new());
        };
        let value: Value = serde_json::from_str(&raw)?;
        if let Some(events) = self
            .snapshots
            .as_mut()
            .and_then(|state| state.receive(&value))
        {
            return Ok(events);
        }
        let usage = (value.get("type").and_then(Value::as_str) == Some("response.done"))
            .then(|| {
                value
                    .pointer("/response/usage")
                    .and_then(Value::as_object)
                    .cloned()
            })
            .flatten();
        let cancelled = match value.get("type").and_then(Value::as_str) {
            Some("response.done")
                if matches!(
                    value.pointer("/response/status").and_then(Value::as_str),
                    Some("cancelled" | "failed" | "incomplete")
                ) =>
            {
                self.cancel_tools()
            }
            _ => None,
        };
        let transcript = (value.get("type").and_then(Value::as_str) == Some("response.created"))
            .then(|| self.final_transcript())
            .flatten();
        Ok(transcript
            .into_iter()
            .chain(self.response_error(&value))
            .chain(cancelled)
            .chain(usage.map(Event::Usage))
            .chain(self.event(&value)?)
            .collect())
    }

    fn failed(&mut self) -> Vec<Event> {
        self.final_transcript().into_iter().collect()
    }

    fn finish(
        &mut self,
        _: &mut Socket,
        _: &VoiceSession,
    ) -> impl Future<Output = Vec<Event>> + Send {
        std::future::ready(self.failed())
    }

    // Results and response.done can arrive in either order. Only the socket
    // worker can request the next turn, after the last companion image.
    fn scheduled(&self) -> Option<(tokio::time::Instant, Self::Action)> {
        (self.owes_response && self.open.is_empty() && !self.active && !self.requested)
            .then(|| (tokio::time::Instant::now(), Action::Continue))
    }
    async fn write(&mut self, socket: &mut Socket, action: Action) -> Result<()> {
        match action {
            Action::Result(id, output, images) => {
                if self.open.contains(&id) {
                    let item = json!({"type":"function_call_output","call_id":id,"output":output});
                    send(
                        socket,
                        &json!({"type":"conversation.item.create","item":item}),
                    )
                    .await?;
                    if let Some(event) = images {
                        send(socket, &event).await?;
                    }
                    self.open.remove(&id);
                }
            }
            Action::Continue => {
                send(socket, &json!({"type":"response.create"})).await?;
                self.requested = true;
                self.owes_response = false;
            }
            Action::Send(event, respond) => {
                send(socket, &event).await?;
                if respond && !self.active && !self.requested && !self.owes_response {
                    send(socket, &json!({"type":"response.create"})).await?;
                    self.requested = true;
                }
            }
            Action::Cancel => {
                // An interruption can arrive after response.done while the
                // application is still executing the tools of that turn.
                self.owes_response = false;
                if self.active || self.requested {
                    send(socket, &json!({"type":"response.cancel"})).await?;
                }
            }
        }
        Ok(())
    }
}
