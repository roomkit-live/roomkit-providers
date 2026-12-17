use super::{OpenAiRealtimeConfig, Result, Secrets, events::Turn};
use crate::websocket::dial;
use roomkit::voice::VoiceSession;
use roomkit_providers_client::realtime::{Event, Protocol, Socket, send, update_session};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

pub(super) enum Action {
    Send(Value, bool),
    Cancel,
}

pub(super) async fn open(
    config: &OpenAiRealtimeConfig,
    update: &Value,
    secrets: &Secrets,
) -> Result<(Socket, Option<String>)> {
    let socket = dial(config.url()?.as_str(), &config.api_key).await?;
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
        let value = serde_json::from_str(&raw)?;
        Ok(self
            .response_error(&value)
            .into_iter()
            .chain(self.event(&value)?)
            .collect())
    }

    async fn write(&mut self, socket: &mut Socket, action: Action) -> Result<()> {
        match action {
            Action::Send(event, respond) => {
                send(socket, &event).await?;
                if respond && !self.active && !self.requested {
                    send(socket, &json!({"type":"response.create"})).await?;
                    self.requested = true;
                }
            }
            Action::Cancel if self.active || self.requested => {
                send(socket, &json!({"type":"response.cancel"})).await?;
            }
            Action::Cancel => {}
        }
        Ok(())
    }
}
