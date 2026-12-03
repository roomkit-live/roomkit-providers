use super::{OpenAiRealtimeConfig, Result, events::Turn};
use crate::websocket::dial;
use futures_util::StreamExt;
use roomkit::voice::VoiceSession;
use roomkit_providers_client::realtime::{Event, Protocol, Socket, send};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

pub(super) enum Action {
    Send(Value, bool),
    Cancel,
}

pub(super) async fn open(
    config: &OpenAiRealtimeConfig,
    update: &Value,
) -> Result<(Socket, Option<String>)> {
    let mut socket = dial(config.url()?.as_str(), &config.api_key).await?;
    send(&mut socket, update).await?;
    let mut id = None;
    while let Some(message) = socket.next().await.transpose()? {
        match message {
            Message::Text(raw) => {
                let v: Value = serde_json::from_str(&raw)?;
                match v.get("type").and_then(Value::as_str) {
                    Some("session.created") => {
                        id = v
                            .pointer("/session/id")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                    }
                    Some("session.updated") => {
                        return Ok((
                            socket,
                            v.pointer("/session/id")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                                .or(id),
                        ));
                    }
                    Some("error") => {
                        return Err(v
                            .pointer("/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("session.update rejected")
                            .to_owned()
                            .into());
                    }
                    _ => {}
                }
            }
            Message::Close(_) => break,
            Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }
    Err("connection closed before session.updated".into())
}

impl Protocol for Turn {
    type Action = Action;

    fn receive(&mut self, _session: &VoiceSession, message: Message) -> Result<Vec<Event>> {
        let Message::Text(raw) = message else {
            return Ok(Vec::new());
        };
        let value = serde_json::from_str(&raw)?;
        Ok(super::events::response_error(&value)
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
