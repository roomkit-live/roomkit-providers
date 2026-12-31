//! The task protocol shared by streaming recognition and synthesis: JSON
//! commands and events in text frames, audio in binary ones.
use crate::{
    Result,
    service::{Service, lost, refused, unreadable},
};
use futures_util::StreamExt;
use roomkit_providers_client::realtime::{Socket, UpgradeRefusal, dial, send};
use serde_json::{Value, json};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

/// What the service runs.
pub(crate) struct Job {
    /// `asr` or `tts`.
    pub(crate) task: &'static str,
    /// The service's name for the operation.
    pub(crate) function: &'static str,
    pub(crate) model: String,
    pub(crate) parameters: Value,
    pub(crate) input: Value,
}

/// One task on a socket. Its ID ties every command and event together.
pub(crate) struct Task {
    id: String,
    provider: &'static str,
}

pub(crate) enum Event<'a> {
    Started,
    /// The payload of an intermediate result.
    Result(&'a Value),
    Finished,
    Other,
}

impl Task {
    pub(crate) fn new(provider: &'static str) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            provider,
        }
    }

    /// Connect and run `job`.
    pub(crate) async fn start(&self, service: &Service, job: &Job) -> Result<Socket> {
        timeout(service.connect_timeout(), async {
            let mut socket = dial(
                &service.socket(),
                "authorization",
                &service.authorization(),
                self.provider,
            )
            .await
            .map_err(|error| {
                if error.is::<UpgradeRefusal>() {
                    return error;
                }
                lost(self.provider)
            })?;
            self.run(&mut socket, job).await?;
            Ok(socket)
        })
        .await
        .map_err(|_| lost(self.provider))?
    }

    /// Start `job` on an open socket and wait until the service accepts input.
    pub(crate) async fn run(&self, socket: &mut Socket, job: &Job) -> Result<()> {
        let payload = json!({
            "task_group": "audio",
            "task": job.task,
            "function": job.function,
            "model": job.model,
            "parameters": job.parameters,
            "input": job.input,
        });
        send(socket, &self.command("run-task", &payload))
            .await
            .map_err(|_| lost(self.provider))?;
        loop {
            let message = socket.next().await.and_then(std::result::Result::ok);
            match message.ok_or_else(|| lost(self.provider))? {
                Message::Text(text) => {
                    let event = parse(&text, self.provider)?;
                    if matches!(self.read(&event)?, Event::Started) {
                        return Ok(());
                    }
                }
                Message::Close(_) => return Err(lost(self.provider)),
                Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
            }
        }
    }

    fn command(&self, action: &str, payload: &Value) -> Value {
        json!({
            "header": {"action": action, "task_id": self.id, "streaming": "duplex"},
            "payload": payload,
        })
    }

    /// More input for a running task.
    pub(crate) fn more(&self, input: &Value) -> Value {
        self.command("continue-task", &json!({"input": input}))
    }

    /// The end of the input. The service answers what it still holds.
    pub(crate) fn finish(&self) -> Value {
        self.command("finish-task", &json!({"input": {}}))
    }

    pub(crate) fn read<'a>(&self, event: &'a Value) -> Result<Event<'a>> {
        let field = |name: &str| event.pointer(name).unwrap_or(&Value::Null);
        // On a kept socket, an earlier task can still have something to say.
        if field("/header/task_id")
            .as_str()
            .is_some_and(|id| id != self.id)
        {
            return Ok(Event::Other);
        }
        match field("/header/event").as_str() {
            Some("task-started") => Ok(Event::Started),
            Some("result-generated") => Ok(Event::Result(field("/payload"))),
            Some("task-finished") => Ok(Event::Finished),
            Some("task-failed") => Err(refused(self.provider, field("/header/error_code"), None)),
            _ => Ok(Event::Other),
        }
    }
}

pub(crate) fn parse(text: &str, provider: &'static str) -> Result<Value> {
    serde_json::from_str(text).map_err(|_| unreadable(provider))
}
