//! Keep status and machine-readable codes without copying service messages or audio.
use serde_json::Value;
use std::fmt;

/// A refusal from Voxtral or a WebSocket close before the transcript completed.
#[derive(Debug)]
pub struct VoxtralSTTError {
    /// HTTP status of a rejected upload, when applicable.
    pub status_code: Option<u16>,
    /// Mistral code or WebSocket close code.
    pub code: Option<String>,
    /// Mistral error type, if supplied.
    pub error_type: Option<String>,
    /// Whether a new request may succeed unchanged.
    pub retryable: bool,
}

fn identifier(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s)
            if !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')) =>
        {
            Some(s.clone())
        }
        Value::String(_) | Value::Bool(_) | Value::Array(_) | Value::Object(_) | Value::Null => {
            None
        }
    }
}

impl VoxtralSTTError {
    pub(super) fn refused(status_code: Option<u16>, body: &Value) -> Self {
        Self {
            status_code,
            code: identifier(&body["code"]),
            error_type: identifier(&body["type"]),
            retryable: matches!(status_code, Some(408 | 429 | 500..=599)),
        }
    }
    pub(super) fn closed(code: Option<u16>) -> Self {
        Self {
            status_code: None,
            code: code.map(|n| n.to_string()),
            error_type: None,
            retryable: matches!(code, None | Some(1011 | 1013)),
        }
    }
}

impl fmt::Display for VoxtralSTTError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Voxtral STT request failed")?;
        if let Some(status) = self.status_code {
            write!(f, " (HTTP {status})")?;
        }
        Ok(())
    }
}
impl std::error::Error for VoxtralSTTError {}

/// Error and success responses are bounded separately. Even a truncated
/// gateway error must retain its status and retry policy.
pub(super) async fn reply(mut response: reqwest::Response) -> super::Result<Value> {
    let status = response.status();
    let limit = if status.is_success() {
        64 * 1024 * 1024
    } else {
        64 * 1024
    };
    let mut data = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(bytes)) if bytes.len() <= limit - data.len() => data.extend_from_slice(&bytes),
            Ok(Some(_)) if status.is_success() => return Err("oversized Voxtral transcript".into()),
            Err(e) if status.is_success() => return Err(e.without_url().into()),
            Ok(_) | Err(_) => break,
        }
    }
    let body = serde_json::from_slice(&data);
    if !status.is_success() {
        return Err(
            VoxtralSTTError::refused(Some(status.as_u16()), &body.unwrap_or_default()).into(),
        );
    }
    Ok(body?)
}
