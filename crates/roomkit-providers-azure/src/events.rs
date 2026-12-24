//! The service appends confirmed words and replaces the provisional suffix.
use crate::Result;
use roomkit::voice::TranscriptionResult;
use serde_json::Value;
use std::fmt;

const PREFIX: &str = "conversation.item.input_audio_transcription.";

/// Error information safe to report without recording response bodies.
#[derive(Debug)]
pub struct AzureMAISTTError {
    /// Service identifier or WebSocket close code.
    pub code: Option<String>,
    /// Error type from the service.
    pub error_type: Option<String>,
    /// Whether the request may succeed on a new stream.
    pub retryable: bool,
    /// HTTP status if the resource refused the WebSocket upgrade.
    pub status_code: Option<u16>,
    message: &'static str,
}

impl fmt::Display for AzureMAISTTError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for AzureMAISTTError {}

impl AzureMAISTTError {
    pub(super) fn new(message: &'static str, retryable: bool) -> Self {
        Self {
            message,
            retryable,
            code: None,
            error_type: None,
            status_code: None,
        }
    }

    pub(super) fn handshake(status: Option<u16>) -> Self {
        Self {
            status_code: status,
            ..Self::new(
                "MAI-Transcribe connection failed",
                matches!(status, None | Some(429 | 500..=599)),
            )
        }
    }

    pub(super) fn closed(code: Option<u16>) -> Self {
        Self {
            code: code.map(|n| n.to_string()),
            ..Self::new(
                "MAI-Transcribe closed before the final transcript",
                matches!(code, None | Some(1000 | 1001 | 1011 | 1013)),
            )
        }
    }

    fn service(event: &Value) -> Self {
        let identifier = |key: &str| {
            event
                .get("error")?
                .get(key)?
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 128
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                })
                .map(str::to_owned)
        };
        let code = identifier("code");
        let error_type = identifier("type");
        let retryable = [code.as_deref(), error_type.as_deref()]
            .into_iter()
            .any(|s| matches!(s, Some("server_error" | "rate_limit_exceeded")));
        Self {
            code,
            error_type,
            ..Self::new("MAI-Transcribe service error", retryable)
        }
    }
}

pub(super) fn checked(event: Value) -> Result<Value> {
    match event.get("type").and_then(Value::as_str) {
        Some("error" | "conversation.item.input_audio_transcription.failed") => {
            Err(AzureMAISTTError::service(&event).into())
        }
        None => Err(AzureMAISTTError::new("invalid MAI-Transcribe event", false).into()),
        Some(_) => Ok(event),
    }
}

#[derive(Default)]
pub(super) struct Transcript {
    confirmed: String,
    shown: String,
}

impl Transcript {
    pub(super) fn accept(&mut self, event: &Value) -> Option<TranscriptionResult> {
        let kind = event
            .get("type")
            .and_then(Value::as_str)?
            .strip_prefix(PREFIX)?;
        match kind {
            "delta" => {
                // Another intermediate follows. Publishing just this prefix would
                // momentarily erase the end of the current guess.
                self.confirmed.push_str(
                    event
                        .get("delta")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                None
            }
            "intermediate" => {
                let suffix = event
                    .get("intermediate")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let current = format!("{}{suffix}", self.confirmed);
                let text = current.trim();
                if text.is_empty() || text == self.shown {
                    return None;
                }
                text.clone_into(&mut self.shown);
                let mut result = TranscriptionResult::new(text);
                result.is_final = false;
                Some(result)
            }
            "completed" => Some(TranscriptionResult::new(
                event
                    .get("transcript")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim(),
            )),
            _ => None,
        }
    }
}
