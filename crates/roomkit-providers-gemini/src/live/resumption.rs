//! What a session needs to go on over another socket. Google ends each
//! connection after about ten minutes, and resumes the session from a handle.
use super::{GeminiLiveConfig, Result, wire};
use roomkit_providers_client::realtime::{Reopening, Socket};
use serde_json::{Value, json};
use std::sync::Arc;

/// Close codes Google gives a session it would refuse again: an invalid
/// argument, a policy violation, an exhausted quota. Python's
/// `_NON_RETRYABLE_CLOSE_CODES`.
const REFUSED: [u16; 3] = [1007, 1008, 1011];

pub(super) struct Resumption {
    config: Arc<GeminiLiveConfig>,
    setup: Value,
    // What was said, for a session Google no longer resumes.
    history: Vec<Value>,
    handle: Option<String>,
    // Whether the handle resumes everything received so far.
    current: bool,
    leaving: bool,
}

impl Resumption {
    pub(super) fn new(config: Arc<GeminiLiveConfig>, setup: Value, history: Vec<Value>) -> Self {
        Self {
            config,
            setup,
            history,
            handle: None,
            current: false,
            leaving: false,
        }
    }

    pub(super) fn receive(&mut self, value: &Value) {
        if value.get("serverContent").is_some() || value.get("toolCall").is_some() {
            self.current = false;
        }
        // While the model answers, the session is not resumable and the update
        // carries no handle. The last one still resumes all but that answer.
        if let Some(handle) = value
            .pointer("/sessionResumptionUpdate/newHandle")
            .and_then(Value::as_str)
            .filter(|handle| !handle.is_empty())
        {
            self.handle = Some(handle.into());
            self.current = true;
        }
        self.leaving |= value.get("goAway").is_some();
    }

    /// Whether Google announced the end of the connection, and gave what
    /// resumes the session without losing its last turn.
    pub(super) fn leaving(&self) -> bool {
        self.leaving && self.current
    }

    pub(super) fn said(&mut self, role: &str, text: &str) {
        self.history
            .push(json!({"role":role,"parts":[{"text":text}]}));
    }

    /// Keeps the instructions and tools a `contextUpdate` replaced.
    pub(super) fn update(&mut self, message: &Value) {
        let Some(setup) = self.setup.get_mut("setup").and_then(Value::as_object_mut) else {
            return;
        };
        if let Some(instruction) = message.pointer("/contextUpdate/systemInstruction") {
            setup.insert("systemInstruction".into(), instruction.clone());
        }
        match message.pointer("/contextUpdate/tools/tools") {
            Some(Value::Array(tools)) if tools.is_empty() => {
                setup.remove("tools");
            }
            Some(tools) => {
                setup.insert("tools".into(), tools.clone());
            }
            None => {}
        }
    }

    /// The session's next socket: resumed, else a new session told what was
    /// said. `None` when Google closed with a `code` it would give again.
    pub(super) fn open(&mut self, code: Option<u16>) -> Option<Reopening> {
        let announced = std::mem::take(&mut self.leaving);
        if !announced && code.is_some_and(|code| REFUSED.contains(&code)) {
            return None;
        }
        let config = Arc::clone(&self.config);
        let (setup, history) = (self.setup.clone(), self.history.clone());
        let handle = self.handle.clone();
        Some(Box::pin(async move {
            if let Some(handle) = handle
                && let Ok(socket) = resume(&config, setup.clone(), &handle).await
            {
                return Ok(socket);
            }
            let (socket, _id) = wire::open(&config, &setup, &history).await?;
            Ok(socket)
        }))
    }
}

async fn resume(config: &GeminiLiveConfig, mut setup: Value, handle: &str) -> Result<Socket> {
    if let Some(resumption) = setup.pointer_mut("/setup/sessionResumption") {
        *resumption = json!({"handle":handle});
    }
    let (socket, _id) = wire::open(config, &setup, &[]).await?;
    Ok(socket)
}
